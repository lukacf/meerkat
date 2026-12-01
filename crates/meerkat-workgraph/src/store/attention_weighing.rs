//! Whether an owed attention turn may start, and the ledger that remembers it.
//!
//! A binding's weighing record says whether a turn is owed for the item's
//! revision, which claim the record is bound to, how many turn starts were
//! committed for the binding and which claim the latest start was made under.
//! `WorkAttentionLifecycleMachine` owns every verdict over it: this module
//! hands the machine the record, the item's revision and raw observations
//! (the item's claim in the binding's target owner key, that claim's lease
//! end, the store's clock, and the ledger's evidence for the record) and
//! mirrors what the machine answers. It decides nothing itself.
//!
//! The record is not part of a binding: no binding that leaves the store
//! carries it. It lives in a ledger of its own beside the bindings. In the
//! durable store that is a table under its own schema domain in the same
//! file; in the memory store a map behind the store's one lock. A store has
//! the ledger only after `ensure_attention_weighing_ledger`, which nothing
//! outside tests calls: without it the store writes no record and every call
//! here answers `AttentionLedgerError::NoLedger`.
//!
//! A record comes into being with its binding, in the transaction that
//! creates it. A binding older than the ledger has none; the adoption of
//! such bindings gives each an unresolved one, and nothing else brings a
//! record into being. A binding whose record is missing has none, and the
//! machine starts nothing for it. A record the ledger's evidence does not
//! carry, and the record of a binding created beside an unresolved start of
//! its item, start nothing either. The way out of an attempt nobody can
//! account for, and the way a row is carried into the ledger's epoch after
//! a declared restore, is one attributed act: the reconciliation. Nothing
//! reads the ledger in order to start a turn, and nothing calls this module
//! yet, so no turn is started, withheld or repeated by it.
//!
//! Nothing inside the state a ledger lives in can tell an ordinary restart
//! from a copy of that whole state put back: both read the same. A turn is
//! therefore started only while the host's continuity witness carries the
//! ledger. The witness is kept by the host outside that state
//! (`AttentionContinuityWitness`); the store holds the one the host gave it
//! and hands the machine its raw values beside the ledger's own two counts
//! with one input, `ObserveAttentionContinuity`; the machine owns the
//! comparison, and its answer goes with every other input of the same act. A store with no witness starts
//! nothing.
//!
//! A witness is enrolled for a ledger by the ledger's own creation, in the
//! creation's transaction, and by nothing else but a declared restore. A
//! ledger that exists and whose witness is missing is closed until a
//! declared restore, whatever its counts: a missing witness beside a file
//! with no start is not evidence of a first activation. On an enrolled
//! ledger a completion, a withdrawal and a reconciliation are taken only
//! through a store handle that holds the witness, and the machine takes
//! them only while that witness carries the ledger: each reads the witness
//! at the head of its own transaction. On a ledger that is not carried
//! nothing starts and nothing is resolved; a declared restore opens it, and
//! every record then waits for its reconciliation, whatever it said.
//!
//! Two rules sit outside the machine, by their nature. That a handle
//! holds a witness at all is a fact about the handle, as "the store has a
//! ledger" is: the store refuses with its own typed error. How a witness
//! settles a pending start and when it unseats itself are the witness's,
//! outside the state the machine's facts live in: the trait states them
//! and the rows of the witness kept in the rows' memory are the checklist
//! a host's witness is run against. That no claim is bound on a ledger
//! that is not carried is the machine's: the bind takes its continuity
//! answer and its arm guards on it. A mark asks no continuity: it starts
//! nothing, raises neither count, and binds only the item's own claim as
//! the item's transaction reads it. That is what lets an item write carry
//! its own mark: the store's item-moving methods that end in `_written_by`
//! make it inside the write's transaction
//! (`mark_in_item_write_transaction`), so a write and its mark commit
//! together or not at all.
//!
//! The acts take the machine's continuity answer as a boolean. That the
//! boolean is the answer for the values of the act's own transaction is
//! the order observe-then-act, kept here: one function sets the member,
//! from the witness's reading and the head read in that transaction, and
//! a reading that asked no witness is not carried.
//!
//! Every start and every resolution is bracketed by the witness: an intent
//! before the ledger writes, the count after a commit that is known. An
//! interrupted or ambiguous one fails closed. A resolution the witness
//! holds an intent for and the ledger does not hold (the process died
//! before the ledger's commit, or after it and the state was then put back
//! to before the resolution: the two cannot be told apart) unseats the
//! witness at its next reading, and nothing starts until a declared
//! restore. That costs availability after a kill at that moment; it never
//! lets an ended turn read as outstanding. What stays undetected is a copy
//! of the state and of the witness taken at one moment.
//!
//! A start that was recorded may have been handed over already; nothing in
//! the record says whether it arrived. The ledger keeps the hand-over
//! target each start was recorded for, and the machine answers whether the
//! same attempt may be handed over again (`classify_attention_attempt`):
//! only to that target, and only when the caller states a de-duplication
//! that holds for it.

use std::sync::Arc;

use chrono::{DateTime, Utc};
#[cfg(not(target_arch = "wasm32"))]
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::{
    AttentionBindingCreator, MemoryWorkGraphState, MemoryWorkGraphStore, attention_key, item_key,
};
#[cfg(not(target_arch = "wasm32"))]
use super::{SqliteWorkGraphStore, select_attention, select_item};
use crate::WorkGraphError;
use crate::machine::{datetime_to_millis, work_owner_key};
use crate::machines::work_attention_lifecycle as attention_dsl;
use crate::types::{
    WorkAttentionBinding, WorkAttentionBindingId, WorkAttentionMode, WorkAttentionStatus, WorkItem,
    WorkItemId, WorkNamespace, WorkOwner, WorkOwnerKey, WorkOwnerKind,
};

type WeighingKey = (String, WorkNamespace, WorkAttentionBindingId);
type WeighingRefusal = attention_dsl::WorkAttentionLifecycleMachineTransitionError;

/// One binding's weighing record: the ten machine members that are not
/// part of the stored binding. The default is the machine's init: no record.
/// A row written before a later member existed reads it as zero; a build
/// that does not know a member reads a row that carries it as unreadable,
/// which is closed for that binding and never "no record". The last member
/// is written only when it is not zero, so a record that holds none of a
/// turn's own writes is stored in the form a build without that member
/// reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AttentionWeighing {
    pub(crate) record: attention_dsl::AttentionWeighingRecord,
    pub(crate) weighed_item_revision: u64,
    /// The `claimed_at` of the claim the record is bound to; 0 = never bound.
    pub(crate) bound_claimed_at_utc_ms: u64,
    /// The turn starts committed for this binding.
    pub(crate) starts: u64,
    /// The `claimed_at` of the claim the latest start was made under; 0 = no
    /// start yet, or a start made with no claim.
    pub(crate) started_claimed_at_utc_ms: u64,
    /// The count of the latest start that ended incomplete with effects
    /// unknown; 0 = none, or acknowledged. It is kept through a later
    /// start, its completion and an ordinary reconciliation: only a
    /// reconciliation that says it acknowledges the end clears it. A later
    /// start that ends incomplete as well replaces it: the member then
    /// names the later start, the earlier end is named nowhere any more,
    /// and one acknowledgment, naming the later count, clears it. While it
    /// stands, no start is made without a marked write: see
    /// `marked_item_revision`.
    #[serde(default)]
    pub(crate) incomplete_end_starts: u64,
    /// The item's revision at which a write by a named writer other than
    /// the binding's own target (a pursuing member included) was last
    /// marked: while a start was outstanding, after it
    /// ended incomplete, or on a record that stands at a revision while an
    /// incomplete end stands unacknowledged; 0 = none. The row's
    /// `marked_by` names the writer. A start made for the mark under the
    /// marker keeps it until that start completes or ends incomplete; a
    /// mark that stands when the end is acknowledged is kept until the
    /// turn it owes starts.
    #[serde(default)]
    pub(crate) marked_item_revision: u64,
    /// For a start made while an incomplete end stands unacknowledged: the
    /// record value that start was made over (ended incomplete, baselined
    /// or weighed); "no record" while no such start stands. A start that
    /// proves to have started nothing puts the record back there, at
    /// `started_over_item_revision`.
    #[serde(default)]
    pub(crate) started_over_record: attention_dsl::AttentionWeighingRecord,
    /// The revision the record stood at when such a start was made; 0
    /// while no such start stands.
    #[serde(default)]
    pub(crate) started_over_item_revision: u64,
    /// The item's revision through which the store recorded the started
    /// turn's own writes: every revision above the started one up to it
    /// was written by the binding's own target, each recorded inside that
    /// write's own transaction, in an unbroken chain from the started
    /// revision; 0 = none recorded. It is 0 whenever the record is not
    /// "started": the completion leaves the record weighed at it, and
    /// every other end of the start drops it. Nothing but the store's own
    /// item writes sets it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) own_writes_through_item_revision: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Who made a write, by name: a member's owner key, or the host operator's
/// principal. It is the name the origin of a commit carries; the host sets
/// that origin on the service a write is made through, and no request
/// carries it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum AttentionWriter {
    /// A member, by the owner key its tools write under.
    Member(WorkOwnerKey),
    /// The host's operator, by principal.
    HostOperator { principal: String },
}

/// Who made the write a mark is sent for. Nobody can say "another" without
/// saying who: the positive value carries the writer's name. It is built
/// from the origin of the commit the mark is sent for and from nothing
/// else; no method outside this crate takes one. The store keeps no origin
/// of a commit per revision (its events and its item rows name no
/// writer), so it cannot fill the writer in itself: the value carried
/// here is the only source of one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum AttentionWriteAttribution {
    /// Nothing is said of who wrote: the commit's origin names nobody.
    #[default]
    NotStated,
    /// The commit's origin names this writer. Every named writer is
    /// another for every record but its own, a pursuer of the item
    /// included: the store compares the name with each binding's target
    /// and decides which records are the writer's own. The variant keeps
    /// the name it had when a caller said who pursues.
    AnotherThanAPursuer { writer: AttentionWriter },
}

impl AttentionWriteAttribution {
    /// The named writer, when the mark names one.
    fn writer(&self) -> Option<&AttentionWriter> {
        match self {
            Self::NotStated => None,
            Self::AnotherThanAPursuer { writer } => Some(writer),
        }
    }
}

/// What an item write carries for the weighing ledger: who made the write,
/// as the origin of the commit says, and the clock the caller read. The
/// store's item-moving methods that end in `_written_by` take one and make
/// the mark in the write's own transaction, so the write and its mark
/// commit together or not at all. Only this crate builds one, from the
/// authenticated origin of the operation that makes the write: it has no
/// public constructor and no request carries it. A store that wraps a store
/// with a ledger hands it on unchanged.
#[derive(Debug, Clone)]
pub struct AttentionItemWriteMark {
    /// `None` for a write that carries no mark: the store's plain
    /// item-moving methods, for which nothing is marked.
    mark: Option<(AttentionWriteAttribution, DateTime<Utc>)>,
    /// The sessions the host says are the named writer's own, as owner
    /// keys of the kind `Session`. A binding can name a member's session
    /// while the member writes under its own key, and the key of a session
    /// is never a member's key: the store cannot tell from the two keys
    /// that such a binding is the writer's. The host can, and says it
    /// here; the store compares these keys with a binding's target and
    /// asks nobody. Empty when the host says of no session that it is the
    /// writer's: a binding that names a session is then another's for this
    /// write. Nothing a writer supplies reaches this member.
    writers_sessions: Vec<WorkOwnerKey>,
}

impl AttentionItemWriteMark {
    /// The mark of a write made by `written_by`, read at `now`: the same
    /// two facts `mark_attention_unweighed_at` takes.
    pub(crate) fn new(written_by: AttentionWriteAttribution, now: DateTime<Utc>) -> Self {
        Self {
            mark: Some((written_by, now)),
            writers_sessions: Vec::new(),
        }
    }

    /// A write that carries no mark.
    pub(crate) fn none() -> Self {
        Self {
            mark: None,
            writers_sessions: Vec::new(),
        }
    }

    /// This mark with the sessions the host says are its named writer's
    /// own: see `the_writers_sessions`, which answers them from the host's
    /// facts of the call.
    #[must_use]
    pub(crate) fn with_the_writers_sessions(
        mut self,
        sessions: impl IntoIterator<Item = WorkOwnerKey>,
    ) -> Self {
        self.writers_sessions = sessions.into_iter().collect();
        self
    }

    /// Who the events of this write are recorded for. A mark that names its
    /// writer names the actor: a member by its own owner key, the host's
    /// operator by the owner key of its principal (kind `Principal`, so it
    /// is never a member's key). The name is the one the host set in the
    /// mark; no request carries it. An operator's principal that is no
    /// valid owner key names nobody the store can record: the events are
    /// then nobody's own, and the write is made all the same. A write that
    /// carries no mark, and a mark that names nobody, are recorded for
    /// `view_actor`, the caller of the store view the write is made
    /// through, exactly as a write through the plain methods is.
    pub(super) fn event_actor(&self, view_actor: Option<&WorkOwnerKey>) -> Option<WorkOwnerKey> {
        match self
            .mark
            .as_ref()
            .and_then(|(written_by, _)| written_by.writer())
        {
            Some(AttentionWriter::Member(key)) => Some(key.clone()),
            Some(AttentionWriter::HostOperator { principal }) => {
                WorkOwnerKey::principal(principal.clone()).ok()
            }
            None => view_actor.cloned(),
        }
    }
}

/// The sessions the host says are a named writer's own, for the mark of
/// one item write (`AttentionItemWriteMark::with_the_writers_sessions`).
/// Two facts of the host answer it, and nothing a writer supplies does:
/// the session the write's call was made in, as the host's dispatch
/// identity names it for that writer (`None` for a call the host ties to
/// no session), and, for each binding of the item whose target is a
/// session, the member the host's resolver says that session is. A
/// session is the writer's when the call was made in it, or when the
/// resolver answers the writer's own key for it.
///
/// A host with no resolver, a session the resolver knows nobody for and a
/// call the host ties to no session leave that session out: a binding
/// that names it is then another's for the write, and its record owes a
/// turn. A resolver that fails fails the answer, and the caller refuses
/// the write, as a service refuses a write whose caller it cannot
/// resolve.
pub(crate) async fn the_writers_sessions(
    resolver: Option<&dyn crate::service::AttentionTargetRealmResolver>,
    writer: &WorkOwnerKey,
    call_session: Option<&meerkat_core::SessionId>,
    bindings_of_the_item: &[WorkAttentionBinding],
) -> Result<Vec<WorkOwnerKey>, WorkGraphError> {
    let mut sessions = Vec::new();
    if let Some(session_id) = call_session {
        sessions.push(WorkOwnerKey::session(session_id.to_string())?);
    }
    let Some(resolver) = resolver else {
        return Ok(sessions);
    };
    for binding in bindings_of_the_item {
        let crate::types::WorkAttentionTarget::Session { session_id } = &binding.target else {
            continue;
        };
        let session = WorkOwnerKey::session(session_id.to_string())?;
        if sessions.contains(&session) {
            continue;
        }
        if resolver
            .member_owner_key_for_session(session_id)
            .await?
            .as_ref()
            == Some(writer)
        {
            sessions.push(session);
        }
    }
    Ok(sessions)
}

/// Why an item write that carries a mark for the weighing ledger did not
/// answer `Ok`. The write and its mark commit together or not at all, so
/// under `Write` and `MarkNotMade` nothing was committed; under
/// `CommitNotKnown` whether both were committed is not known.
///
/// A fourth answer is no error: the machine has no arm for the mark or the
/// move on a record (nobody is named on a started record, the binding is
/// not active, the record is unresolved or of another epoch, the writer's
/// own record already owed a turn). That is a refusal on purpose: the
/// write is made and answered `Ok`, and that record is left as it was.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AttentionMarkedWriteError {
    /// The item write itself was refused or failed before its commit
    /// call, exactly as the method without the suffix answers it: a stale
    /// revision, a missing item, a refusal of the item's machine, a
    /// storage failure. A storage failure while the mark was read or
    /// written is this as well. Nothing was committed.
    #[error(transparent)]
    Write(#[from] WorkGraphError),
    /// The write was valid, and whether it owes a mark could not be told
    /// or the mark could not be recorded: the weighing record named here,
    /// its binding or the ledger's head does not read. The write was not
    /// made, because a write that owes a mark is never committed without
    /// it. A caller refuses its operation with this answer. Asking again
    /// later through the same method is safe: nothing was committed. The
    /// method without the suffix is no way around it: it would commit the
    /// write without the mark it owes. `binding_id` is `None` when the
    /// ledger's head is what does not read: every write that carries a
    /// mark through a handle that holds a witness is then refused so,
    /// until the head reads again.
    #[error(
        "the item write was not made: its mark for the attention weighing ledger could not be made (binding {binding_id:?}): {detail}"
    )]
    MarkNotMade {
        binding_id: Option<String>,
        detail: String,
    },
    /// The commit call of the write's transaction failed. Whether the
    /// write and its mark were committed is NOT known: the call can fail
    /// after the transaction became durable as well as before. The two
    /// went the same way, and the item read again tells which. A caller
    /// neither reports the write as not made nor makes it again on this
    /// answer. `detail` is the storage engine's text, for a log; it
    /// decides nothing. The method without the suffix answers the same
    /// failure as it always did, `WorkGraphError::Store` with that text.
    #[error(
        "the commit call of the item write failed and whether the write and its mark were committed is not known; read the item again: {detail}"
    )]
    CommitNotKnown { detail: String },
}

impl AttentionMarkedWriteError {
    /// The answer of the method without the suffix: such a write carries
    /// no mark, so the write's own error and its commit call's failure
    /// are all that can reach it, each as that method always answered it.
    pub(super) fn into_write_error(self) -> WorkGraphError {
        match self {
            Self::Write(error) => error,
            Self::CommitNotKnown { detail } => WorkGraphError::Store(detail),
            not_made @ Self::MarkNotMade { .. } => WorkGraphError::Store(not_made.to_string()),
        }
    }

    fn mark_not_made(binding_id: Option<&str>, detail: impl std::fmt::Display) -> Self {
        Self::MarkNotMade {
            binding_id: binding_id.map(str::to_string),
            detail: detail.to_string(),
        }
    }
}

/// The answer of a marked write as the service's entries answer it: the
/// write's own error as it is, and the two answers of the ledger's part
/// each as a typed variant of its own. They ask for opposite next steps
/// (ask again; read the item first), so neither is ever folded into a
/// store failure's text. The methods without the suffix do not come this
/// way: see `into_write_error`.
impl From<AttentionMarkedWriteError> for WorkGraphError {
    fn from(error: AttentionMarkedWriteError) -> Self {
        match error {
            AttentionMarkedWriteError::Write(error) => error,
            AttentionMarkedWriteError::MarkNotMade { binding_id, detail } => {
                Self::AttentionMarkNotMade { binding_id, detail }
            }
            AttentionMarkedWriteError::CommitNotKnown { detail } => Self::CommitNotKnown { detail },
        }
    }
}

/// The answer of an item-moving transaction that may have ended with a
/// typed answer of its own: `typed` when the transaction was let go for a
/// mark it could not make, or when its commit call failed; the
/// transaction's own answer otherwise.
pub(super) fn marked_write<T>(
    written: Result<T, WorkGraphError>,
    typed: Option<AttentionMarkedWriteError>,
) -> Result<T, AttentionMarkedWriteError> {
    match typed {
        Some(typed) => Err(typed),
        None => written.map_err(AttentionMarkedWriteError::Write),
    }
}

/// The marks one item write makes in the memory store: the rows to write
/// with it, read before the write changes anything.
#[derive(Debug, Default)]
pub(super) struct AttentionItemWriteMarks(Vec<(WeighingKey, AttentionLedgerRow)>);

/// One row of the ledger: a binding's record with what the ledger knows of
/// it. `item_id` and `target_key` are the binding's as the row was first
/// written; `epoch` is the ledger's epoch at the row's last write;
/// `row_revision` counts the row's writes. `marked_by` names the writer of
/// the write the record's marked revision stands for: it is written with
/// that mark and is `None` whenever the record carries no mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionLedgerRow {
    pub(crate) weighing: AttentionWeighing,
    pub(crate) item_id: String,
    pub(crate) target_key: String,
    pub(crate) epoch: u64,
    pub(crate) row_revision: u64,
    pub(crate) marked_by: Option<AttentionWriter>,
}

/// The ledger's head: the identity minted when the ledger was created and
/// kept by a declared restore, the epoch, the store-wide count of committed
/// starts, which only a start raises, and the store-wide count of committed
/// resolutions, which every completion, withdrawal and reconciliation
/// raises. Neither count is ever lowered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionLedgerHeadFacts {
    pub(crate) store_identity: String,
    pub(crate) epoch: u64,
    pub(crate) committed_starts: u64,
    pub(crate) committed_resolutions: u64,
    /// A continuity witness was enrolled for this ledger, by its creation
    /// or by a declared restore. It says that a witness is required, not
    /// that one is bound now: a declared restore sets it before it binds
    /// the witness, and a ledger whose witness could not be bound stays
    /// closed.
    pub(crate) enrolled: bool,
}

/// What `ensure_attention_weighing_ledger` found or did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttentionLedgerCreation {
    /// The store already had its ledger. Nothing was created and no witness
    /// was enrolled: an existing ledger is enrolled by a declared restore
    /// only.
    Existed,
    /// The ledger was created and the witness the store holds was enrolled
    /// for it in the same act.
    CreatedEnrolled,
    /// The ledger was created with no witness enrolled: the store holds
    /// none, the witness refused (its reason is kept), or the file already
    /// held ledger rows. It starts nothing until a declared restore.
    CreatedClosed { witness_refusal: Option<String> },
}

/// What `ensure_attention_weighing_ledger_enrolled` answers when the store
/// has a ledger a continuity witness is enrolled for. Enrolled is not
/// carried: whether the witness carries the ledger now is the settling
/// reading's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttentionEnrolledLedger {
    /// The ledger was created and the witness the store holds was enrolled
    /// for it in the same act.
    Created,
    /// The ledger existed and a witness is enrolled for it.
    Existed,
}

/// Why a host that opted in has no ledger a continuity witness is enrolled
/// for. Each is a state of its own: none is a storage failure but the last.
#[derive(Debug)]
pub(crate) enum AttentionLedgerNotEnrolled {
    /// The store holds no continuity witness. Nothing was written: no
    /// ledger was created, and a ledger that exists, enrolled or closed, is
    /// not this handle's to start on. From the creation it is answered
    /// before anything is read.
    NoWitnessHeld,
    /// The witness refused the enrollment. No ledger was created.
    WitnessRefused { reason: String },
    /// The ledger exists and no witness is enrolled for it: it starts
    /// nothing until a declared restore.
    ExistsClosed,
    /// The file held rows of an earlier ledger whose head was lost. The
    /// head was created closed, and committed: the declared restore opens
    /// it. The next start finds a ledger that exists closed.
    CreatedClosedOverEarlierRows,
    /// The file's ledger is of a version this binary does not know. This
    /// binary neither reads nor writes it, and nothing was written.
    UnknownVersion { version: i64 },
    /// The commit call of the creation failed. Whether the ledger was
    /// created is NOT known: the call can fail after the head became
    /// durable as well as before. It is never the store failure below, which
    /// wrote nothing. The host reads the head again before anything else;
    /// its next start does: it finds the ledger, enrolled or closed, or
    /// creates it. `detail` is the storage engine's text, for a log.
    CommitNotKnown { detail: String },
    /// The store failed.
    Store(Box<WorkGraphError>),
}

impl std::fmt::Display for AttentionLedgerNotEnrolled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoWitnessHeld => f.write_str(
                "the store holds no continuity witness for its attention weighing ledger; nothing was written",
            ),
            Self::WitnessRefused { reason } => write!(
                f,
                "the continuity witness refused the enrollment and no attention weighing ledger was created: {reason}"
            ),
            Self::ExistsClosed => f.write_str(
                "the attention weighing ledger exists and no continuity witness is enrolled for it; it starts nothing until a declared restore",
            ),
            Self::CreatedClosedOverEarlierRows => f.write_str(
                "the file held rows of an earlier attention weighing ledger whose head was lost; the ledger was created closed and starts nothing until a declared restore",
            ),
            Self::UnknownVersion { version } => write!(
                f,
                "the attention weighing ledger is of version {version}, which this binary does not know; it was neither read nor written. Start the release that wrote it, or a later one"
            ),
            Self::CommitNotKnown { detail } => write!(
                f,
                "the commit call of the attention weighing ledger's creation failed and whether the ledger was created is not known; read its head again: {detail}"
            ),
            Self::Store(error) => {
                write!(f, "the store of the attention weighing ledger failed: {error}")
            }
        }
    }
}

/// Why the ledger answered nothing. These are the store's refusals, a type
/// apart from the machine's verdicts.
#[derive(Debug)]
pub(crate) enum AttentionLedgerError {
    /// The store has no weighing ledger: nothing is recorded and nothing
    /// starts.
    NoLedger,
    /// The file has a weighing ledger of a version this binary does not
    /// know. This binary neither reads nor writes it: nothing is recorded
    /// and nothing starts.
    UnknownLedgerVersion {
        version: i64,
    },
    /// The file has a weighing ledger of an earlier version, which this
    /// binary migrates when a host creates or starts its ledger
    /// (`ensure_attention_weighing_ledger` and the opted-in creation). Until
    /// then this binary neither reads nor writes it: nothing is recorded
    /// and nothing starts.
    EarlierLedgerVersion {
        version: i64,
    },
    /// The acknowledgment of an incomplete end was asked while a later
    /// start of the binding is outstanding, the start counted
    /// `outstanding_starts`. Nothing was written. That start's own end
    /// (its completion, its withdrawal or its end without completing) or
    /// its ordinary reconciliation comes first; the acknowledgment is
    /// taken after it. The machine says so with an effect of its own.
    AcknowledgmentAwaitsALaterStart {
        outstanding_starts: u64,
    },
    /// The binding's row cannot be read as a record this binary knows. It is
    /// closed: never read as "no record".
    UnreadableRow {
        binding_id: String,
        detail: String,
    },
    /// The row was written by another writer since it was read.
    StaleRow {
        binding_id: String,
    },
    /// The machine refused the act: the record, the item or the ledger's
    /// evidence does not allow it. Nothing was written. `act` says which
    /// act; `refusal` is the machine's own answer.
    Refused {
        act: &'static str,
        refusal: WeighingRefusal,
    },
    /// The host's continuity witness refused a step of a start: the intent
    /// could not be made durable (the start is then not recorded), or the
    /// witness could not record the ledger's commit (the start is recorded
    /// and stays "started"; nothing may be handed over on this answer), or
    /// the declared restore could not bind it to the ledger again.
    ContinuityWitness {
        detail: String,
    },
    /// A completion, a withdrawal, a reconciliation or the ask whether an
    /// attempt may be handed over again came through a store handle that
    /// holds no continuity witness, on a ledger a witness is enrolled for.
    /// Nothing was written and nothing was answered: the act is the
    /// witness holder's, and a turn whose end this handle could not record
    /// is not this handle's to run.
    WitnessNotHeld,
    /// The read of the records that await a reconciliation was asked on a
    /// ledger the host's continuity witness does not carry. No record is
    /// listed: a reconciliation is taken only on a carried ledger, so the
    /// declared restore comes first.
    ContinuityNotCarried,
    /// A read of the ledger's records was asked while the host's continuity
    /// witness holds a resolution it was told of and has not counted yet.
    /// Not settled yet, and not closed: the next act that settles counts
    /// the resolution or unseats the witness. A read never settles: the
    /// acts that do are a decision, the ask whether an attempt may be
    /// handed over again, a completion, a withdrawal, a reconciliation and
    /// the settling reading a host makes at its start.
    /// It is answered only when the witness's epoch is the ledger's. No
    /// record is listed; the same read may be asked again after one of
    /// those acts.
    AnnouncementOutstanding,
    /// The commit call of the act's transaction failed. Whether the act was
    /// committed is NOT known: the call can fail after the write became
    /// durable as well as before. It is never a store failure that wrote
    /// nothing, so it has a variant of its own and is never folded into
    /// `Store`. Nothing was told to the continuity witness: its intents
    /// stay, and its next reading settles them against what the ledger
    /// holds. The caller reads the record again before anything else and
    /// does not repeat the act on this answer. `detail` is the storage
    /// engine's text, for a log; it decides nothing.
    CommitNotKnown {
        detail: String,
    },
    Store(Box<WorkGraphError>),
}

impl From<WorkGraphError> for AttentionLedgerError {
    fn from(error: WorkGraphError) -> Self {
        Self::Store(Box::new(error))
    }
}

/// What the machine answered when asked whether an owed turn may start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttentionTurnStartDecision {
    /// The start is committed; `starts` is the count after it.
    Started { starts: u64 },
    /// The record is weighed at the item's revision: no turn is owed.
    UpToDate,
    /// A start is outstanding, at the item's revision or behind it: no second
    /// turn is started until that start's completion.
    AlreadyStarted,
    /// The record's claim is lost: it is bound to a claim the target no
    /// longer holds, the target's own claim lapsed, or another owner key
    /// holds the item. A bound record never returns to "never bound":
    /// after its target releases the claim it reads so until the target
    /// claims again, though nobody holds the item.
    ClaimLost,
    /// The binding is not Active.
    NotActive,
    /// The binding has no record: it is never called owed.
    NoRecord,
    /// The ledger's evidence does not carry the record: it is of another
    /// epoch, names another item or target, or is ahead of its item.
    Untrusted,
    /// The binding was created beside an unresolved start of its item.
    Unresolved,
    /// The host has not opted in to starting attention turns: nothing
    /// starts and nothing is written, whatever the record says.
    OptedOut,
    /// The host's continuity witness does not carry the ledger (the store
    /// holds none, or it is absent, unreadable, another ledger's, of
    /// another epoch, or ahead or behind in either count): nothing starts
    /// and nothing is written until a declared restore sets the witness in
    /// place again and the record is reconciled.
    ContinuityNotCarried,
    /// An incomplete end, with effects unknown, stands unacknowledged and
    /// no write by a named writer other than the binding's target is marked
    /// past the
    /// revision the record stands at: nothing starts and nothing is
    /// written. It is answered for a record whose latest start ended
    /// incomplete, and for a record that was reconciled or weighed since
    /// while the end's marker stands: an ordinary reconciliation is no
    /// permission to start for a write nobody is named for. The record
    /// waits for a named write or for the operator's act.
    EndedIncomplete,
    /// A turn is owed and the machine refused this start: the projection is
    /// behind the item, or the offer was made under a count the record has
    /// passed.
    Refused { refusal: WeighingRefusal },
}

/// What a start is offered under: the binding revision and the item revision
/// the hand-over was projected from, and the count of starts it was offered
/// under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionTurnStartOffer {
    pub(crate) expected_binding_revision: u64,
    pub(crate) projected_item_revision: u64,
    pub(crate) offered_starts: u64,
    /// Whom the turn will be handed to when the start is recorded: an
    /// opaque value of the caller's (the member's session). The ledger
    /// keeps it with the start; it decides nothing at the start.
    pub(crate) handover_target: String,
    /// The host's switch as the caller read it from configuration: starting
    /// attention turns is opt-in. It is handed to the machine as it is; the
    /// machine refuses a start while it is off.
    pub(crate) turn_starts_enabled: bool,
}

/// The raw claim observations the machine compares. 0 stands for "none".
/// `held_elsewhere` says that the item carries a claim under an owner key
/// that is not the target's, whatever that claim's lease says. That is
/// stricter than a live claim: another owner's lapsed claim closes the
/// weighing and the start until its lapse is observed on the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClaimObservation {
    claimed_at_utc_ms: u64,
    lease_expires_at_utc_ms: u64,
    now_utc_ms: u64,
    held_elsewhere: bool,
}

/// The three raw evidence observations the machine compares: the epoch the
/// record's row was written in, the ledger's epoch, and whether the row
/// names this binding's item and target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LedgerEvidence {
    record_epoch: u64,
    ledger_epoch: u64,
    record_names_binding: bool,
}

/// What the host's continuity witness holds, as raw values: whether it
/// names this ledger (false when it is absent, unreadable, of an unknown
/// version, another ledger's, or unseated), its epoch, its count of
/// committed starts and its count of committed resolutions. The machine
/// owns the comparison with the ledger's own epoch and counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttentionContinuityReading {
    pub(crate) names_ledger: bool,
    pub(crate) epoch: u64,
    pub(crate) starts: u64,
    pub(crate) resolutions: u64,
    /// The witness's own word, given only by the reading that settles
    /// nothing: it was told of a resolution it has not counted yet, so it
    /// names nothing for this moment. Not settled yet, not closed: the
    /// next settling reading counts the resolution or unseats the witness.
    /// The reading then carries the witness's own epoch in `epoch`, and a
    /// read takes the word only at the ledger's epoch: in another epoch no
    /// settling reading settles the announcement, and the read's answer
    /// is that the ledger is not carried. It is never inferred from the
    /// counts, and the settling reading never sets it.
    pub(crate) announcement_outstanding: bool,
}

impl AttentionContinuityReading {
    /// Whether this reading says "not settled yet" for a ledger at
    /// `ledger_epoch`: the witness's word that an announcement is
    /// outstanding, taken only at the ledger's own epoch. Every read of
    /// the ledger asks it here, so the comparison is made in one place; in
    /// another epoch the machine's answer for the reading stands.
    pub(crate) const fn not_settled_yet_at(&self, ledger_epoch: u64) -> bool {
        self.announcement_outstanding && self.epoch == ledger_epoch
    }

    /// The reading of a store with no witness: it names no ledger, so
    /// nothing starts.
    pub(crate) const fn names_nothing() -> Self {
        Self {
            names_ledger: false,
            epoch: 0,
            starts: 0,
            resolutions: 0,
            announcement_outstanding: false,
        }
    }
}

/// One attempt: the binding and the count its start brings the record to.
/// It is the same identity from the record through the witness, the
/// hand-over, the run, the completion, the read and the receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionAttemptId {
    pub(crate) realm_id: String,
    pub(crate) namespace: WorkNamespace,
    pub(crate) binding_id: WorkAttentionBindingId,
    pub(crate) starts: u64,
}

/// What the witness reads the ledger through: one snapshot, the calling
/// transaction's or lock's own.
pub(crate) trait AttentionLedgerView {
    fn head(&self) -> AttentionLedgerHeadFacts;
    /// The start count of a binding's record, `None` when it has no row.
    fn binding_starts(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Option<u64>;
}

/// The host's continuity witness, as the ledger calls it. The host keeps it
/// outside the state the ledger lives in: a copy of that whole state put
/// back reads, from inside, exactly as an ordinary restart does, and only
/// something the copy cannot take with it can tell the two apart.
///
/// A start is told to the witness in two steps around the ledger's commit:
/// the intent before it, the commit after it. A cut between the two leaves
/// an intent that names exactly one attempt; the witness settles it at its
/// next `reading` from the ledger's own row. Nothing is handed over before
/// `start_committed` succeeded. A seated witness names the ledger only when
/// both counts are level and no start is pending: counts of starts that
/// differ after the settling, and a start the settling can roll neither
/// forward nor back, unseat it.
///
/// A resolution (a completion, a withdrawal, a reconciliation) is told to
/// the witness in the same two steps: `intend_resolution` before the ledger
/// writes it, `resolutions_committed` after a commit that is known. At a
/// `reading` the witness compares what it was told to expect with what the
/// ledger holds. The ledger holds exactly the announced count of
/// resolutions: the witness counts them. It holds fewer: an announced
/// resolution is missing, which is either a process that died before the
/// ledger's commit or a state put back to before the resolution, and the
/// witness cannot tell which. It holds more: every resolution is announced
/// before the ledger writes it, so no history of this witness and this
/// ledger has that. In both cases the witness unseats itself durably and
/// names nothing until a declared restore binds it again, so a later
/// resolution cannot bring the counts level again over a record that lost
/// its end. A committed count above every announcement is refused the same
/// way.
///
/// The ledger withdraws an intent (`start_not_committed`,
/// `resolution_not_committed`) only when its transaction certainly did not
/// commit, and before it lets the transaction go. When the commit call
/// itself fails, its fate is not known: nothing is told, the intent stays,
/// and the next `reading` settles it.
///
/// What this does not see: a copy of the state and of the witness from one
/// moment.
///
/// An implementation is unwind safe, by the two bounds below: a store
/// holds its witness across a caught panic and vouches for nothing. A
/// panic inside one of its calls must leave it answering from state no
/// call left half written, or refusing; never a count a panicking call
/// had begun to change.
pub(crate) trait AttentionContinuityWitness:
    Send + Sync + std::panic::UnwindSafe + std::panic::RefUnwindSafe
{
    /// The witness's values, after a pending intent is settled against
    /// `ledger` and the ledger's count of resolutions is compared with the
    /// announced one. It may write, so it is called only inside the store's
    /// write transaction or lock.
    fn reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading;
    /// The witness's values as they are stored. It never writes and settles
    /// nothing: the call for a read outside the write serialization. While
    /// the witness was told of a resolution it has not counted, it names
    /// nothing and says so with `announcement_outstanding`, carrying its
    /// own epoch.
    fn observed_reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading;
    /// Whether the witness holds the intent of a start that no settling
    /// has rolled forward or back. It never writes: the call for a read
    /// outside the write serialization, made after `observed_reading`. A
    /// read takes the unsettled reading as final only when this answers
    /// `false`: with a start pending, the settling reading may roll it
    /// back, count it or unseat the witness, and only that reading knows.
    /// The provided answer is `true`: a witness that cannot say is asked
    /// its settling reading. An implementation that answers `false`
    /// vouches that a settling reading would find no start to settle.
    fn start_pending(&self) -> bool {
        true
    }
    /// The ledger is about to commit this start; `ledger_starts_after` is
    /// the ledger's count of committed starts once it has. An error means
    /// the intent is not durable: the start is then not recorded.
    fn intend_start(
        &self,
        attempt: &AttentionAttemptId,
        ledger_starts_after: u64,
    ) -> Result<(), String>;
    /// The ledger committed the start. An error means nothing is handed
    /// over on this call.
    fn start_committed(
        &self,
        attempt: &AttentionAttemptId,
        ledger_starts_after: u64,
    ) -> Result<(), String>;
    /// The ledger did not commit the start.
    fn start_not_committed(&self, attempt: &AttentionAttemptId);
    /// The ledger is about to commit a resolution;
    /// `ledger_resolutions_after` is its count of committed resolutions
    /// once it has. An error means the announcement is not durable: the
    /// resolution is then not recorded. A witness that durably names
    /// nothing answers Ok and keeps nothing: it has no continuity left to
    /// protect.
    fn intend_resolution(&self, ledger_resolutions_after: u64) -> Result<(), String>;
    /// The ledger committed a resolution; `ledger_resolutions_after` is its
    /// count of committed resolutions since, which is the count it
    /// announced. An error undoes nothing: the witness finds the ledger at
    /// the announced count at its next reading. A count above every
    /// announcement is refused, and the witness unseats itself.
    fn resolutions_committed(&self, ledger_resolutions_after: u64) -> Result<(), String>;
    /// The ledger did not commit the resolution it announced.
    fn resolution_not_committed(&self, ledger_resolutions_after: u64);
    /// The ledger is about to be created with this identity: write the
    /// witness for it, at epoch 1 with zero counts and no intent. Only the
    /// ledger's creation calls it, inside its transaction and before the
    /// commit. Allowed where no witness exists and over a witness at epoch 1
    /// with zero counts and no intent (a creation that was cut before its
    /// commit, or a ledger nothing ever started on); refused over any other
    /// witness. On a refusal the ledger is created closed.
    fn enroll(&self, store_identity: &str) -> Result<(), String>;
    /// Bind the witness to the ledger as its head stands. Only the declared
    /// restore calls it, after it has raised the ledger's epoch.
    fn reseat(&self, head: &AttentionLedgerHeadFacts) -> Result<(), String>;
}

/// The continuity observation of one decision: the witness's raw values and
/// the ledger's own two counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ContinuityObservation {
    reading: AttentionContinuityReading,
    ledger_starts: u64,
    ledger_resolutions: u64,
}

impl ContinuityObservation {
    /// The acts that do not ask the witness (a mark, a completion, a
    /// withdrawal, a reconciliation) read none.
    /// A made-up observation the machine answers "carried" for, at the
    /// given epoch: for `record_verdict_if_carried` and rows.
    fn carried_at(ledger_epoch: u64) -> Self {
        Self {
            reading: AttentionContinuityReading {
                names_ledger: true,
                epoch: ledger_epoch,
                starts: 0,
                resolutions: 0,
                announcement_outstanding: false,
            },
            ledger_starts: 0,
            ledger_resolutions: 0,
        }
    }

    const NOT_READ: Self = Self {
        reading: AttentionContinuityReading::names_nothing(),
        ledger_starts: 0,
        ledger_resolutions: 0,
    };
}

/// The witness's answer as the ledger's own typed error.
fn witness_refused(detail: String) -> AttentionLedgerError {
    AttentionLedgerError::ContinuityWitness { detail }
}

/// The ask whether one attempt may be handed over again: the count its
/// start brought the record to, the hand-over target the caller would hand
/// it to now, the de-duplication the caller states it relies on, and the
/// host's switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionAttemptAsk {
    pub(crate) attempt_starts: u64,
    pub(crate) handover_target: String,
    pub(crate) deduplication: attention_dsl::AttentionHandoverDeduplication,
    pub(crate) turn_starts_enabled: bool,
}

/// The machine's answer to an `AttentionAttemptAsk`, with the record it was
/// given for: the record's count and the revision it was started at are
/// the attempt's own values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttentionAttemptReading {
    pub(crate) verdict: attention_dsl::AttentionAttemptVerdict,
    pub(crate) weighing: AttentionWeighing,
}

/// One reading of a binding, its item, its ledger row and the clock: what
/// every weighing input is built from.
#[derive(Debug, Clone)]
struct WeighingScene {
    binding: WorkAttentionBinding,
    weighing: AttentionWeighing,
    item_revision: u64,
    claim: ClaimObservation,
    evidence: LedgerEvidence,
    continuity: ContinuityObservation,
    /// The machine's answer whether `continuity` carries the ledger. A
    /// reading that asked no witness is not carried.
    continuity_carried: bool,
    /// The hand-over target the ledger recorded with the record's latest
    /// start, when it recorded one.
    handover_target: Option<String>,
}

impl WeighingScene {
    /// The same reading with the hand-over target the ledger recorded for
    /// the record's latest start.
    fn with_handover_target(mut self, handover_target: Option<String>) -> Self {
        self.handover_target = handover_target;
        self
    }

    /// The same reading with the continuity observation an act took, and
    /// the machine's answer whether that observation carries the ledger.
    fn with_continuity(
        mut self,
        continuity: ContinuityObservation,
    ) -> Result<Self, WorkGraphError> {
        self.continuity_carried = observe_continuity_carried(
            &self.binding,
            self.weighing,
            continuity,
            self.evidence.ledger_epoch,
        )?;
        self.continuity = continuity;
        Ok(self)
    }

    /// The same reading as if the host's witness carried the ledger. For
    /// rows only: an act built on it would run on made-up counts.
    #[cfg(test)]
    fn assuming_continuity(self) -> Result<Self, WorkGraphError> {
        let assumed = ContinuityObservation::carried_at(self.evidence.ledger_epoch);
        self.with_continuity(assumed)
    }
}

/// The record's own verdict as it would read on a carried ledger with the
/// host's switch on: for a read that shows the record beside the witness's
/// values. Only the verdict comes back, never a reading an act could be
/// built on. The machine gives both answers.
fn record_verdict_if_carried(
    scene: &WeighingScene,
) -> Result<attention_dsl::AttentionWeighingVerdict, WorkGraphError> {
    let assumed = ContinuityObservation::carried_at(scene.evidence.ledger_epoch);
    let carried = scene.clone().with_continuity(assumed)?;
    classify_weighing(&carried, carried.weighing, true)
}

/// Ask the machine whether a continuity observation carries the ledger: the
/// witness's raw values, the ledger's epoch and its own two counts go in,
/// one answer comes out. Fails closed when the machine refuses or emits
/// anything but exactly one answer.
fn observe_continuity_carried(
    binding: &WorkAttentionBinding,
    weighing: AttentionWeighing,
    continuity: ContinuityObservation,
    ledger_epoch: u64,
) -> Result<bool, WorkGraphError> {
    let input = attention_dsl::WorkAttentionLifecycleInput::ObserveAttentionContinuity {
        witness_names_ledger: continuity.reading.names_ledger,
        witness_epoch: continuity.reading.epoch,
        ledger_epoch,
        witness_starts: continuity.reading.starts,
        ledger_starts: continuity.ledger_starts,
        witness_resolutions: continuity.reading.resolutions,
        ledger_resolutions: continuity.ledger_resolutions,
    };
    let (_, transition) = apply_weighing(binding, weighing, input)
        .map_err(|refusal| refused(binding, "the continuity observation", &refusal))?;
    let mut observed = None;
    for effect in transition.effects() {
        if let attention_dsl::WorkAttentionLifecycleEffect::AttentionContinuityObserved { carried } =
            effect
            && observed.replace(*carried).is_some()
        {
            return Err(WorkGraphError::Store(format!(
                "attention binding {} emitted multiple continuity answers",
                binding.binding_id
            )));
        }
    }
    observed.ok_or_else(|| {
        WorkGraphError::Store(format!(
            "attention binding {} emitted no continuity answer",
            binding.binding_id
        ))
    })
}

/// The machine's answer whether a continuity observation carries the
/// ledger, asked for the ledger itself and not for one binding: for a read
/// that must refuse before any row. The comparison reads no member of a
/// binding's state, so a machine in its first state gives the same answer
/// every binding's machine gives.
fn ledger_continuity_carried(
    continuity: ContinuityObservation,
    ledger_epoch: u64,
) -> Result<bool, WorkGraphError> {
    let input = attention_dsl::WorkAttentionLifecycleInput::ObserveAttentionContinuity {
        witness_names_ledger: continuity.reading.names_ledger,
        witness_epoch: continuity.reading.epoch,
        ledger_epoch,
        witness_starts: continuity.reading.starts,
        ledger_starts: continuity.ledger_starts,
        witness_resolutions: continuity.reading.resolutions,
        ledger_resolutions: continuity.ledger_resolutions,
    };
    let failed = |what: String| {
        WorkGraphError::Store(format!(
            "the attention ledger's continuity observation {what}"
        ))
    };
    let mut authority = attention_dsl::WorkAttentionLifecycleMachineAuthority::recover_from_state(
        crate::types::WorkAttentionMachineState::default(),
    )
    .map_err(|refusal| failed(format!("found no machine: {refusal:?}")))?;
    let transition =
        attention_dsl::WorkAttentionLifecycleMachineMutator::apply(&mut authority, input)
            .map_err(|refusal| failed(format!("was refused: {refusal:?}")))?;
    let mut observed = None;
    for effect in transition.effects() {
        if let attention_dsl::WorkAttentionLifecycleEffect::AttentionContinuityObserved { carried } =
            effect
            && observed.replace(*carried).is_some()
        {
            return Err(failed("was answered more than once".to_string()));
        }
    }
    observed.ok_or_else(|| failed("was not answered".to_string()))
}

/// Read the item's stored claim as the binding's target sees it: the claim's
/// time and lease end when the item is claimed under the target's owner key,
/// zeros otherwise, and whether another owner key holds the item. Whether a
/// claim is live, lost or standing is the machine's to say.
fn observe_claim(
    item: &WorkItem,
    binding: &WorkAttentionBinding,
    now: DateTime<Utc>,
) -> Result<ClaimObservation, WorkGraphError> {
    let target_key = work_owner_key(&WorkOwner::new(binding.target.owner_key()?))?;
    let claimed_at_utc_ms = if item.machine_state.claim_owner_key.as_ref() == Some(&target_key) {
        item.machine_state.claimed_at_utc_ms.unwrap_or(0)
    } else {
        0
    };
    let lease_expires_at_utc_ms = if claimed_at_utc_ms == 0 {
        0
    } else {
        item.machine_state.lease_expires_at_utc_ms.unwrap_or(0)
    };
    let held_elsewhere = item
        .machine_state
        .claim_owner_key
        .as_ref()
        .is_some_and(|owner_key| owner_key != &target_key);
    Ok(ClaimObservation {
        claimed_at_utc_ms,
        lease_expires_at_utc_ms,
        now_utc_ms: datetime_to_millis(now),
        held_elsewhere,
    })
}

/// Read the ledger's evidence for a binding's row. With no row there is
/// nothing to distrust: the machine reads "no record" whatever the evidence.
fn observe_evidence(
    binding: &WorkAttentionBinding,
    row: Option<&AttentionLedgerRow>,
    ledger_epoch: u64,
) -> LedgerEvidence {
    match row {
        None => LedgerEvidence {
            record_epoch: ledger_epoch,
            ledger_epoch,
            record_names_binding: true,
        },
        Some(row) => LedgerEvidence {
            record_epoch: row.epoch,
            ledger_epoch,
            record_names_binding: row_names_binding(&row.item_id, &row.target_key, binding),
        },
    }
}

/// Whether a ledger row names its binding: the item and the target the row
/// was first written for are the binding's. The one comparison behind the
/// evidence every act hands the machine and behind the count of rows no
/// reconciliation can take.
fn row_names_binding(
    row_item_id: &str,
    row_target_key: &str,
    binding: &WorkAttentionBinding,
) -> bool {
    row_item_id == binding.work_ref.item_id.as_str()
        && row_target_key == binding.target.target_key()
}

fn weighing_scene(
    binding: &WorkAttentionBinding,
    item: &WorkItem,
    row: Option<&AttentionLedgerRow>,
    ledger_epoch: u64,
    now: DateTime<Utc>,
) -> Result<WeighingScene, WorkGraphError> {
    Ok(WeighingScene {
        binding: binding.clone(),
        weighing: row.map(|row| row.weighing).unwrap_or_default(),
        item_revision: item.revision,
        claim: observe_claim(item, binding, now)?,
        evidence: observe_evidence(binding, row, ledger_epoch),
        continuity: ContinuityObservation::NOT_READ,
        continuity_carried: false,
        handover_target: None,
    })
}

/// Recover the machine from the binding's stored state with the record's
/// ten members filled in, apply one input, and read the record back from
/// the machine's next state.
fn apply_weighing(
    binding: &WorkAttentionBinding,
    weighing: AttentionWeighing,
    input: attention_dsl::WorkAttentionLifecycleInput,
) -> Result<
    (
        AttentionWeighing,
        attention_dsl::WorkAttentionLifecycleMachineTransition,
    ),
    WeighingRefusal,
> {
    let mut state = binding.machine_state.clone();
    state.weighing_record = weighing.record;
    state.weighed_item_revision = weighing.weighed_item_revision;
    state.bound_claimed_at_utc_ms = weighing.bound_claimed_at_utc_ms;
    state.weighing_starts = weighing.starts;
    state.started_claimed_at_utc_ms = weighing.started_claimed_at_utc_ms;
    state.incomplete_end_starts = weighing.incomplete_end_starts;
    state.marked_item_revision = weighing.marked_item_revision;
    state.started_over_record = weighing.started_over_record;
    state.started_over_item_revision = weighing.started_over_item_revision;
    state.own_writes_through_item_revision = weighing.own_writes_through_item_revision;
    let mut authority =
        attention_dsl::WorkAttentionLifecycleMachineAuthority::recover_from_state(state)?;
    let transition =
        attention_dsl::WorkAttentionLifecycleMachineMutator::apply(&mut authority, input)?;
    let next = authority.state();
    Ok((
        AttentionWeighing {
            record: next.weighing_record,
            weighed_item_revision: next.weighed_item_revision,
            bound_claimed_at_utc_ms: next.bound_claimed_at_utc_ms,
            starts: next.weighing_starts,
            started_claimed_at_utc_ms: next.started_claimed_at_utc_ms,
            incomplete_end_starts: next.incomplete_end_starts,
            marked_item_revision: next.marked_item_revision,
            started_over_record: next.started_over_record,
            started_over_item_revision: next.started_over_item_revision,
            own_writes_through_item_revision: next.own_writes_through_item_revision,
        },
        transition,
    ))
}

/// The machine's refusal of a mark, a completion, a withdrawal or a
/// reconciliation, as the ledger's own typed error.
fn machine_refused(act: &'static str, refusal: WeighingRefusal) -> AttentionLedgerError {
    AttentionLedgerError::Refused { act, refusal }
}

fn refused(
    binding: &WorkAttentionBinding,
    what: &str,
    refusal: &WeighingRefusal,
) -> WorkGraphError {
    WorkGraphError::InvalidTransition(format!(
        "attention binding {} refused {what}: {refusal:?}",
        binding.binding_id
    ))
}

fn classify_input(
    scene: &WeighingScene,
    turn_starts_enabled: bool,
) -> attention_dsl::WorkAttentionLifecycleInput {
    attention_dsl::WorkAttentionLifecycleInput::ClassifyAttentionWeighing {
        item_revision: scene.item_revision,
        claimed_at_utc_ms: scene.claim.claimed_at_utc_ms,
        lease_expires_at_utc_ms: scene.claim.lease_expires_at_utc_ms,
        now_utc_ms: scene.claim.now_utc_ms,
        claim_held_elsewhere: scene.claim.held_elsewhere,
        turn_starts_enabled,
        continuity_carried: scene.continuity_carried,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
    }
}

/// Whether a named writer is the binding's own target: the comparison the
/// ledger can make, since it reads the binding with the mark. A target
/// whose key cannot be read is taken as the writer, which leaves the
/// record closed. Every named writer that is not the binding's target is
/// another for its record, whatever else it holds of the item: nothing
/// asks who pursues, for a mark sent by its own call and for the mark of
/// an item write alike (`mark_in_item_write_transaction`).
fn writer_is_the_bindings_target(binding: &WorkAttentionBinding, writer: &AttentionWriter) -> bool {
    target_is_the_writer(binding.target.owner_key(), writer).unwrap_or(true)
}

/// Whether a named writer is the owner a target's key reads as: a member
/// by its owner key, the host's operator when the target is a principal
/// of the operator's name. `None` when the key cannot be read: then
/// neither "the writer" nor "another" can be said, and each caller says
/// what that means for it.
fn target_is_the_writer(
    target: Result<WorkOwnerKey, WorkGraphError>,
    writer: &AttentionWriter,
) -> Option<bool> {
    let target = target.ok()?;
    Some(match writer {
        AttentionWriter::Member(key) => *key == target,
        AttentionWriter::HostOperator { principal } => {
            target.kind == WorkOwnerKind::Principal && target.id == *principal
        }
    })
}

fn mark_input(
    scene: &WeighingScene,
    expected_binding_revision: u64,
    written_by: &AttentionWriteAttribution,
) -> attention_dsl::WorkAttentionLifecycleInput {
    let (written_by, writer_is_the_bindings_target) = match written_by.writer() {
        None => (attention_dsl::AttentionWriteAttribution::NotStated, false),
        Some(writer) => (
            attention_dsl::AttentionWriteAttribution::AnotherThanAPursuer,
            writer_is_the_bindings_target(&scene.binding, writer),
        ),
    };
    attention_dsl::WorkAttentionLifecycleInput::MarkAttentionUnweighed {
        expected_revision: expected_binding_revision,
        item_revision: scene.item_revision,
        claimed_at_utc_ms: scene.claim.claimed_at_utc_ms,
        lease_expires_at_utc_ms: scene.claim.lease_expires_at_utc_ms,
        now_utc_ms: scene.claim.now_utc_ms,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
        written_by,
        writer_is_the_bindings_target,
    }
}

fn pursuer_write_input(
    scene: &WeighingScene,
    expected_binding_revision: u64,
    written_item_revision: u64,
) -> attention_dsl::WorkAttentionLifecycleInput {
    attention_dsl::WorkAttentionLifecycleInput::WeighAttentionPursuerWrite {
        expected_revision: expected_binding_revision,
        item_revision: scene.item_revision,
        written_item_revision,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
    }
}

fn bind_input(scene: &WeighingScene) -> attention_dsl::WorkAttentionLifecycleInput {
    attention_dsl::WorkAttentionLifecycleInput::BindAttentionClaim {
        item_revision: scene.item_revision,
        claimed_at_utc_ms: scene.claim.claimed_at_utc_ms,
        lease_expires_at_utc_ms: scene.claim.lease_expires_at_utc_ms,
        now_utc_ms: scene.claim.now_utc_ms,
        continuity_carried: scene.continuity_carried,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
    }
}

fn start_input(
    scene: &WeighingScene,
    offer: &AttentionTurnStartOffer,
) -> attention_dsl::WorkAttentionLifecycleInput {
    attention_dsl::WorkAttentionLifecycleInput::RecordAttentionTurnStart {
        expected_revision: offer.expected_binding_revision,
        projected_item_revision: offer.projected_item_revision,
        item_revision: scene.item_revision,
        offered_starts: offer.offered_starts,
        claimed_at_utc_ms: scene.claim.claimed_at_utc_ms,
        lease_expires_at_utc_ms: scene.claim.lease_expires_at_utc_ms,
        now_utc_ms: scene.claim.now_utc_ms,
        claim_held_elsewhere: scene.claim.held_elsewhere,
        turn_starts_enabled: offer.turn_starts_enabled,
        continuity_carried: scene.continuity_carried,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
    }
}

fn completion_input(
    scene: &WeighingScene,
    item_revision: u64,
    offered_starts: u64,
    weighed_through_item_revision: u64,
) -> attention_dsl::WorkAttentionLifecycleInput {
    attention_dsl::WorkAttentionLifecycleInput::RecordAttentionTurnCompleted {
        item_revision,
        offered_starts,
        observed_item_revision: scene.item_revision,
        weighed_through_item_revision,
        continuity_carried: scene.continuity_carried,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
    }
}

/// Ask the machine whether one attempt may be handed over again. Whether
/// the target that is offered now is the one the ledger recorded with the
/// record's latest start is a raw observation of the store's, as "the row
/// names this binding" is; a start recorded with no target has none. Fails
/// closed when the machine refuses or emits anything but exactly one
/// verdict.
fn classify_attempt(
    scene: &WeighingScene,
    ask: &AttentionAttemptAsk,
) -> Result<AttentionAttemptReading, WorkGraphError> {
    let binding = &scene.binding;
    let handover_target_is_recorded = !ask.handover_target.is_empty()
        && scene.handover_target.as_deref() == Some(ask.handover_target.as_str());
    let input = attention_dsl::WorkAttentionLifecycleInput::ClassifyAttentionAttempt {
        attempt_starts: ask.attempt_starts,
        handover_target_is_recorded,
        deduplication: ask.deduplication,
        item_revision: scene.item_revision,
        claimed_at_utc_ms: scene.claim.claimed_at_utc_ms,
        lease_expires_at_utc_ms: scene.claim.lease_expires_at_utc_ms,
        now_utc_ms: scene.claim.now_utc_ms,
        claim_held_elsewhere: scene.claim.held_elsewhere,
        turn_starts_enabled: ask.turn_starts_enabled,
        continuity_carried: scene.continuity_carried,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
    };
    let (_, transition) = apply_weighing(binding, scene.weighing, input)
        .map_err(|refusal| refused(binding, "the attempt classification", &refusal))?;
    let mut classified = None;
    for effect in transition.effects() {
        if let attention_dsl::WorkAttentionLifecycleEffect::AttentionAttemptClassified { verdict } =
            effect
            && classified.replace(*verdict).is_some()
        {
            return Err(WorkGraphError::Store(format!(
                "attention binding {} emitted multiple attempt verdicts",
                binding.binding_id
            )));
        }
    }
    let verdict = classified.ok_or_else(|| {
        WorkGraphError::Store(format!(
            "attention binding {} emitted no attempt verdict",
            binding.binding_id
        ))
    })?;
    Ok(AttentionAttemptReading {
        verdict,
        weighing: scene.weighing,
    })
}

/// Ask the machine for its verdict. Fails closed when the machine refuses to
/// classify or emits anything but exactly one verdict.
fn classify_weighing(
    scene: &WeighingScene,
    weighing: AttentionWeighing,
    turn_starts_enabled: bool,
) -> Result<attention_dsl::AttentionWeighingVerdict, WorkGraphError> {
    let binding = &scene.binding;
    let (_, transition) = apply_weighing(
        binding,
        weighing,
        classify_input(scene, turn_starts_enabled),
    )
    .map_err(|refusal| refused(binding, "the weighing classification", &refusal))?;
    let mut classified = None;
    for effect in transition.effects() {
        if let attention_dsl::WorkAttentionLifecycleEffect::AttentionWeighingClassified { verdict } =
            effect
            && classified.replace(*verdict).is_some()
        {
            return Err(WorkGraphError::Store(format!(
                "attention binding {} emitted multiple weighing verdicts",
                binding.binding_id
            )));
        }
    }
    classified.ok_or_else(|| {
        WorkGraphError::Store(format!(
            "attention binding {} emitted no weighing verdict",
            binding.binding_id
        ))
    })
}

/// The mark, through the machine's mark arms. Its ordinary form is the
/// unweighed mark: it takes a record that exists back to never weighed,
/// bound to the target's live claim when there is one. It reaches only the
/// mark arms, so it cannot record a start. The machine refuses it on a
/// missing, untrusted or unresolved record and on a record weighed at the
/// item's revision: a mark carries no actor and no reason, so it brings
/// nothing into being and reopens nothing.
///
/// A record at "started" and a record whose start ended incomplete are
/// never taken back to never weighed. There the mark keeps the record's
/// state and stores the item's revision as the revision of a write by a
/// named writer other than the binding's target, only past the started
/// revision and never lowered: after an incomplete end that mark is what
/// owes one turn. `written_by` is who made the write, as the caller read
/// it from the origin of the commit it was told of. The machine is handed
/// two raw facts of it: whether a writer is named, and whether that writer
/// is the binding's own target, which is compared here. The machine takes
/// a mark on a started or an ended-incomplete record only when a writer
/// is named and is not the target: a commit that names nobody, and a write
/// by the binding's own target, leave such a record as it is. The
/// unweighed mark does not ask it. While an incomplete end stands
/// unacknowledged the same holds for a record that stands at a revision:
/// only a named mark past that revision is taken, and the unweighed mark
/// is refused. The caller writes the row with `next_row_written_by`, which
/// keeps the writer's name beside the marked revision.
fn mark_in(
    scene: &WeighingScene,
    expected_binding_revision: u64,
    written_by: &AttentionWriteAttribution,
) -> Result<AttentionWeighing, AttentionLedgerError> {
    apply_weighing(
        &scene.binding,
        scene.weighing,
        mark_input(scene, expected_binding_revision, written_by),
    )
    .map(|(marked, _)| marked)
    .map_err(|refusal| machine_refused("the unweighed mark", refusal))
}

/// The mark of one binding for an item write, made where the write is
/// made: the machine's mark arms over the binding and the record as the
/// write's own transaction reads them, with the item as the write left it,
/// so the revision the mark stores is exactly the one the write made. The
/// binding's revision is the one read there.
///
/// Three answers, kept apart. `Ok(Some(row))` is the row to write.
/// `Ok(None)` writes nothing and lets the write stand: the arm the machine
/// took left the record and the name beside its mark as they were (a mark
/// made twice is one mark), or the machine has no arm for this mark on
/// this record, which is a refusal on purpose and is said quietly in the
/// log. `Err` is a mark that could not be made: the claim of the item
/// could not be read for the binding, or the binding's stored state does
/// not recover into the machine. Whether a mark is owed is then not known,
/// and the write is not made.
fn mark_row_for_item_write(
    binding: &WorkAttentionBinding,
    item: &WorkItem,
    row: &AttentionLedgerRow,
    ledger_epoch: u64,
    written_by: &AttentionWriteAttribution,
    now: DateTime<Utc>,
) -> Result<Option<AttentionLedgerRow>, AttentionMarkedWriteError> {
    let binding_id = binding.binding_id.as_str();
    let scene = weighing_scene(binding, item, Some(row), ledger_epoch, now)
        .map_err(|error| AttentionMarkedWriteError::mark_not_made(Some(binding_id), error))?;
    let marked = match mark_in(&scene, binding.machine_state.revision, written_by) {
        Ok(marked) => marked,
        // The machine has no arm that takes this mark on this record: the
        // guard of every arm is false, or the binding's phase takes no mark.
        Err(AttentionLedgerError::Refused {
            refusal:
                refusal @ (WeighingRefusal::GuardRejected { .. }
                | WeighingRefusal::NoMatchingTransition { .. }),
            ..
        }) => {
            tracing::debug!(
                %binding_id,
                ?refusal,
                "the machine has no arm for the mark of an item write; the write stands and the record is left"
            );
            return Ok(None);
        }
        Err(error) => {
            return Err(AttentionMarkedWriteError::mark_not_made(
                Some(binding_id),
                format!("{error:?}"),
            ));
        }
    };
    let next = next_row_written_by(
        binding,
        Some(row),
        marked,
        ledger_epoch,
        written_by.writer(),
    );
    if next.weighing == row.weighing && next.marked_by == row.marked_by {
        return Ok(None);
    }
    Ok(Some(next))
}

/// The writer's own record, moved by its own write where the write is
/// made. The store itself tells the machine's pursuer-write arm each
/// revision the write's transaction made, in order, from the revision the
/// transaction read the item at (`previous_item_revision`) to the revision
/// it left the item at: one revision for most writes, two for a claim or a
/// readiness observation that refreshes the item first. Both ends are the
/// transaction's own facts, and the item's compare-and-set proves that
/// nobody else wrote between them, so every revision of the step is this
/// write's. Nothing is told after the commit, by anybody.
///
/// Three answers, kept apart. `Ok(Some(row))` is the row to write: for a
/// record that stands at a revision, the record at the written revision,
/// with no mark, no start and no count moved; for a record whose turn is
/// started, the same started record with the written revision stored as
/// the last of the turn's own writes the store recorded, which the
/// completion of that start leaves the record weighed at. `Ok(None)` moves
/// nothing: the machine refused a step on purpose. It takes a step only on
/// a binding that is active or paused, and only while the chain is
/// unbroken: a record that stands at a revision must stand at exactly the
/// revision the transaction read, with nothing marked; a started record
/// must have the written revision follow the started revision, or the last
/// own write recorded, with nothing marked past the started revision. A
/// record that already owed a turn (it stood behind the item, or was never
/// weighed, or carries another's mark), a started record after anybody
/// else's write, a record whose turn ended incomplete and an unresolved
/// record are left as stored, and what was owed stays owed. A refusal is
/// never read as the write being weighed. `Err` is a move that could not
/// be judged: the claim of the item could not be read for the binding, or
/// the binding's stored state does not recover into the machine; the
/// write is then not made.
fn moved_row_for_own_write(
    binding: &WorkAttentionBinding,
    item: &WorkItem,
    previous_item_revision: u64,
    row: &AttentionLedgerRow,
    ledger_epoch: u64,
    now: DateTime<Utc>,
) -> Result<Option<AttentionLedgerRow>, AttentionMarkedWriteError> {
    let binding_id = binding.binding_id.as_str();
    let scene = weighing_scene(binding, item, Some(row), ledger_epoch, now)
        .map_err(|error| AttentionMarkedWriteError::mark_not_made(Some(binding_id), error))?;
    let mut weighing = scene.weighing;
    let mut written_item_revision = previous_item_revision;
    while written_item_revision < item.revision {
        written_item_revision += 1;
        let step = pursuer_write_input(
            &scene,
            binding.machine_state.revision,
            written_item_revision,
        );
        match apply_weighing(&scene.binding, weighing, step) {
            Ok((moved, _)) => weighing = moved,
            Err(
                refusal @ (WeighingRefusal::GuardRejected { .. }
                | WeighingRefusal::NoMatchingTransition { .. }),
            ) => {
                tracing::debug!(
                    %binding_id,
                    ?refusal,
                    "the machine does not move the writer's own record over this write; the record is left as stored and what it owed it still owes"
                );
                return Ok(None);
            }
            Err(refusal) => {
                return Err(AttentionMarkedWriteError::mark_not_made(
                    Some(binding_id),
                    format!("{refusal:?}"),
                ));
            }
        }
    }
    if weighing == row.weighing {
        return Ok(None);
    }
    Ok(Some(next_row(binding, Some(row), weighing, ledger_epoch)))
}

/// The decision, and the only writer of a start. The observation, the
/// verdict and the committed start are taken from one reading of the
/// binding, the item, the record, the ledger and the clock. A start the
/// machine refuses writes nothing; before it, the decision may have bound
/// the record to a changed claim (the record's claim time changes then, its
/// value and its count do not). A record at "started" takes no bind and
/// answers `AlreadyStarted` whether or not the item or the claim has moved
/// since: only the completion of that start or a reconciliation ends it.
/// While the host's switch is off the answer is `OptedOut` and nothing is
/// written, not even a claim bind; the same holds for
/// `ContinuityNotCarried` while the host's witness does not carry the
/// ledger. The second value is the record to write, when the decision
/// changed it.
fn decide_in(
    scene: &WeighingScene,
    offer: &AttentionTurnStartOffer,
) -> Result<(AttentionTurnStartDecision, Option<AttentionWeighing>), WorkGraphError> {
    let binding = &scene.binding;
    let mut weighing = scene.weighing;
    let mut written = None;
    let mut verdict = classify_weighing(scene, weighing, offer.turn_starts_enabled)?;
    if verdict == attention_dsl::AttentionWeighingVerdict::ClaimChanged {
        // A live claim in the target's key the record is not bound to: the
        // machine binds the record to it, and the verdict is taken once
        // more. What was owed stays owed.
        let (bound, _) = apply_weighing(binding, weighing, bind_input(scene))
            .map_err(|refusal| refused(binding, "the claim binding", &refusal))?;
        weighing = bound;
        written = Some(bound);
        verdict = classify_weighing(scene, weighing, offer.turn_starts_enabled)?;
    }
    let decision = match verdict {
        attention_dsl::AttentionWeighingVerdict::Owed => {
            match apply_weighing(binding, weighing, start_input(scene, offer)) {
                Ok((started, _)) => {
                    written = Some(started);
                    AttentionTurnStartDecision::Started {
                        starts: started.starts,
                    }
                }
                Err(refusal) => AttentionTurnStartDecision::Refused { refusal },
            }
        }
        attention_dsl::AttentionWeighingVerdict::UpToDate => AttentionTurnStartDecision::UpToDate,
        attention_dsl::AttentionWeighingVerdict::Started => {
            AttentionTurnStartDecision::AlreadyStarted
        }
        attention_dsl::AttentionWeighingVerdict::ClaimLost => {
            tracing::warn!(
                binding_id = %binding.binding_id,
                item_id = %binding.work_ref.item_id,
                "attention weighing record is bound to a claim its target no longer holds; no turn is started"
            );
            AttentionTurnStartDecision::ClaimLost
        }
        attention_dsl::AttentionWeighingVerdict::NotActive => AttentionTurnStartDecision::NotActive,
        attention_dsl::AttentionWeighingVerdict::NoRecord => AttentionTurnStartDecision::NoRecord,
        attention_dsl::AttentionWeighingVerdict::Untrusted => {
            tracing::warn!(
                binding_id = %binding.binding_id,
                item_id = %binding.work_ref.item_id,
                "attention weighing record is not carried by the ledger's evidence; no turn is started"
            );
            AttentionTurnStartDecision::Untrusted
        }
        attention_dsl::AttentionWeighingVerdict::Unresolved => {
            AttentionTurnStartDecision::Unresolved
        }
        attention_dsl::AttentionWeighingVerdict::OptedOut => AttentionTurnStartDecision::OptedOut,
        attention_dsl::AttentionWeighingVerdict::ContinuityNotCarried => {
            tracing::warn!(
                binding_id = %binding.binding_id,
                item_id = %binding.work_ref.item_id,
                "the host's continuity witness does not carry the attention weighing ledger; no turn is started"
            );
            AttentionTurnStartDecision::ContinuityNotCarried
        }
        attention_dsl::AttentionWeighingVerdict::EndedIncomplete => {
            AttentionTurnStartDecision::EndedIncomplete
        }
        attention_dsl::AttentionWeighingVerdict::ClaimChanged => {
            return Err(WorkGraphError::Store(format!(
                "attention binding {} still reads a changed claim after binding it",
                binding.binding_id
            )));
        }
    };
    Ok((decision, written))
}

/// The completion of a started turn. It takes no claim observation and no
/// binding revision, and reaches only the completion arms, so it cannot
/// record a start and never moves the count. It completes only its own
/// start: the count must be the offer's plus one. It is accepted in every
/// phase of the binding: a turn that ran did end, whatever was done to its
/// binding meanwhile. Like every resolution it is taken only while
/// continuity is carried. `item_revision` names the start (the revision the
/// turn was started at). It clears only what the store itself recorded:
/// the record is left weighed at the last of the turn's own writes the
/// store recorded inside those writes' own transactions, and at the
/// started revision when it recorded none. A write made during the turn
/// that the store could not attribute to the binding's target (a plain
/// write, a write that names nobody, the target's own write after
/// anybody else's) then still owes a turn; a write by a named other that
/// was marked past the started revision keeps its mark and its writer's
/// name through the completion, and one more turn is owed for it.
/// `weighed_through_item_revision` is what the turn's caller says of how
/// far the turn wrote. It is kept in the signature and decides nothing:
/// the machine does not read it, so no caller moves the record past what
/// the store recorded and no caller clears a mark.
fn complete_in(
    scene: &WeighingScene,
    item_revision: u64,
    offered_starts: u64,
    weighed_through_item_revision: u64,
) -> Result<AttentionWeighing, AttentionLedgerError> {
    apply_weighing(
        &scene.binding,
        scene.weighing,
        completion_input(
            scene,
            item_revision,
            offered_starts,
            weighed_through_item_revision,
        ),
    )
    .map(|(weighed, _)| weighed)
    .map_err(|refusal| machine_refused("the turn completion", refusal))
}

fn withdrawal_input(
    scene: &WeighingScene,
    item_revision: u64,
    offered_starts: u64,
) -> attention_dsl::WorkAttentionLifecycleInput {
    attention_dsl::WorkAttentionLifecycleInput::WithdrawAttentionTurnStart {
        item_revision,
        offered_starts,
        observed_item_revision: scene.item_revision,
        continuity_carried: scene.continuity_carried,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
        claimed_at_utc_ms: scene.claim.claimed_at_utc_ms,
        lease_expires_at_utc_ms: scene.claim.lease_expires_at_utc_ms,
        now_utc_ms: scene.claim.now_utc_ms,
        claim_held_elsewhere: scene.claim.held_elsewhere,
    }
}

/// The withdrawal of a start whose turn did not run, on a typed word that
/// says so: the admission that was to take the turn answered, in the
/// hand-over's own call, that it did not take it, or the continuation it
/// queued ended, before any model call, with a typed result that says it
/// was not run (refused at apply as stale, superseded or abandoned). The
/// attempt started nothing. The record goes back to never weighed: the turn
/// is owed again and a later start is made under the next count. Only that
/// very start is withdrawn (the revision it was decided at and the count
/// it was offered under). An error, a timeout or a cut says nothing of the
/// kind, and the record then stays "started". A start made while an
/// incomplete end stands unacknowledged is never left "never weighed":
/// nothing starts under the marker without a named mark, so its withdrawal
/// puts the record back to the value and the revision it was started over.
/// The mark it was made for, and its writer's name, stand again only while
/// the binding is Active and the claim the start was made under still
/// stands, as the store reads the item's claim with the withdrawal; then
/// the named write owes its one turn again, under the next count.
/// Otherwise the record is put back without the mark: closed until a new
/// named write or the acknowledgment. The withdrawn count stays spent.
fn withdraw_in(
    scene: &WeighingScene,
    item_revision: u64,
    offered_starts: u64,
) -> Result<AttentionWeighing, AttentionLedgerError> {
    apply_weighing(
        &scene.binding,
        scene.weighing,
        withdrawal_input(scene, item_revision, offered_starts),
    )
    .map(|(withdrawn, _)| withdrawn)
    .map_err(|refusal| machine_refused("the withdrawal of a start", refusal))
}

/// The end of a started turn's run that did not complete, as its caller read
/// it from the runtime's durable terminal receipt of the input bound to the
/// start. Raw facts: the machine decides what they mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttentionTurnEnd {
    /// The revision the start was decided at.
    pub(crate) item_revision: u64,
    /// The count the start was offered under.
    pub(crate) offered_starts: u64,
    /// How the input ended. `NoneOnRecord` when no receipt was read.
    pub(crate) terminal: attention_dsl::AttentionRunTerminal,
    /// The runtime's count of stage attempts for the input.
    pub(crate) stage_attempts: u64,
    /// The receipt is of the input whose key is this start's attempt
    /// identity. False when the receipt is missing, unreadable or of
    /// another input.
    pub(crate) receipt_names_the_start: bool,
}

fn turn_end_input(
    scene: &WeighingScene,
    end: &AttentionTurnEnd,
) -> attention_dsl::WorkAttentionLifecycleInput {
    attention_dsl::WorkAttentionLifecycleInput::RecordAttentionTurnEnded {
        item_revision: end.item_revision,
        offered_starts: end.offered_starts,
        observed_item_revision: scene.item_revision,
        terminal: end.terminal,
        stage_attempts: end.stage_attempts,
        receipt_names_the_start: end.receipt_names_the_start,
        continuity_carried: scene.continuity_carried,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
        claimed_at_utc_ms: scene.claim.claimed_at_utc_ms,
        lease_expires_at_utc_ms: scene.claim.lease_expires_at_utc_ms,
        now_utc_ms: scene.claim.now_utc_ms,
        claim_held_elsewhere: scene.claim.held_elsewhere,
    }
}

/// The end of a started turn's run that did not complete. It is a
/// resolution: it takes no binding revision, is
/// taken only while continuity is carried, and names its start as a
/// completion does (the revision it was decided at and the count it was
/// offered under). The machine makes the split from the raw facts. With a
/// receipt that names the start, an end without completing and any stage
/// attempt, the record is left "ended incomplete": what the run did is not
/// known, the old request is never sent again, and nothing starts until a
/// write by a named writer other than the binding's target is marked past
/// the started revision or
/// an operator reconciles the record. With the same receipt and no stage
/// attempt at all, the attempt started nothing and the record is left as a
/// withdrawal leaves it: for a start made while an earlier incomplete end
/// stands unacknowledged that is the record it was started over, with its
/// mark only while the claim stands, which is why the item's claim is
/// handed to the machine with the end. An end with a stage attempt of
/// such a start clears the mark it was made for: that named write was
/// attempted and is never owed again. Anything else is refused and writes
/// nothing: no
/// receipt, a receipt of another input, a completed run (its completion
/// settles it), another count or revision, an untrusted row, a ledger that
/// is not carried, a binding that is not Active.
fn end_turn_in(
    scene: &WeighingScene,
    end: &AttentionTurnEnd,
) -> Result<AttentionWeighing, AttentionLedgerError> {
    apply_weighing(&scene.binding, scene.weighing, turn_end_input(scene, end))
        .map(|(ended, _)| ended)
        .map_err(|refusal| machine_refused("the incomplete end of a turn", refusal))
}

/// A reconciliation as its actor gives it: the binding revision and the item
/// revision the actor read, the count of the attempt the actor names, the
/// host's grant, and who reconciles and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionReconciliation {
    pub(crate) expected_binding_revision: u64,
    /// The item's revision the actor read: the fence. The store reads the
    /// item's revision itself and the machine compares the two.
    pub(crate) fenced_item_revision: u64,
    /// The start count of the attempt the actor names.
    pub(crate) offered_starts: u64,
    /// The host's word that the actor may reconcile. The machine refuses
    /// anything but a grant; what backs a grant is not decided here.
    pub(crate) grant: attention_dsl::AttentionReconciliationGrant,
    /// What the actor reaches for: one record it names and judges, or one
    /// of the records a ledger left behind a boundary. Handed to the
    /// machine as given: under the second the machine refuses a record
    /// started in the ledger's current epoch.
    pub(crate) scope: attention_dsl::AttentionReconciliationScope,
    /// The actor's own word that this act acknowledges an incomplete end:
    /// `offered_starts` then names the count of the start that ended
    /// incomplete. Only such an act clears the record's marker of that
    /// end; it is taken on a named record the ledger's evidence carries.
    /// It leaves the record baselined at the item's revision, whether
    /// the record still stands at the incomplete end or has moved on: no
    /// write made before the acknowledgment and named for nobody owes a
    /// turn, and from then on the ordinary rule reads the item. A write
    /// by a named writer that is marked when the acknowledgment is taken
    /// is owed work and stays owed: the mark and its writer's name are
    /// kept, the record is left behind its item, and one turn starts for
    /// it by the ordinary rule. It is refused, typed, while a later start
    /// is outstanding (`AttentionLedgerError::AcknowledgmentAwaitsALaterStart`).
    /// An acknowledgment says that the end was seen, never that its
    /// effects are known or safe.
    pub(crate) acknowledges_incomplete_end: bool,
    /// Who reconciles. Kept in the receipt; it decides nothing.
    pub(crate) principal: String,
    /// Why. Kept in the receipt; it decides nothing.
    pub(crate) reason: String,
}

/// What a reconciliation left behind, kept beside the ledger's rows: which
/// record it took out of which attempt, at which item revision, by whom and
/// why. A working form: nothing outside this crate reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionReconciliationReceipt {
    pub(crate) binding_id: String,
    pub(crate) item_id: String,
    /// The item's revision the record was left baselined at.
    pub(crate) item_revision: u64,
    /// The count of the attempt that was reconciled.
    pub(crate) starts: u64,
    /// The record's value before the act.
    pub(crate) reconciled_from: attention_dsl::AttentionWeighingRecord,
    /// The count of the start whose incomplete end this act acknowledged;
    /// 0 when it acknowledged none. An acknowledging act baselines the
    /// record at `item_revision`, unless a write by a named writer was
    /// marked when it was taken: then the mark is kept, the record is
    /// left behind its item and `item_revision` is the fence only.
    /// Acknowledged is not safe: the receipt says who saw the end, never
    /// what the run did.
    pub(crate) acknowledged_incomplete_end_starts: u64,
    /// The revision of the write by a named writer that was marked when
    /// this act acknowledged an incomplete end and that the act kept owed;
    /// 0 when it kept none. With a kept mark the record was left behind
    /// its item, at the revision it stood at, and `item_revision` is the
    /// fence only; without one an acknowledging act left the record
    /// baselined at `item_revision`. It is the machine's word, taken from
    /// its effect, and stays true after the owed turn starts and the row's
    /// mark is spent.
    pub(crate) kept_marked_item_revision: u64,
    pub(crate) principal: String,
    pub(crate) reason: String,
    /// When the act was made: the clock reading the store took for it,
    /// which the durable store writes beside the receipt.
    pub(crate) at: DateTime<Utc>,
}

fn reconcile_input(
    scene: &WeighingScene,
    reconciliation: &AttentionReconciliation,
) -> attention_dsl::WorkAttentionLifecycleInput {
    attention_dsl::WorkAttentionLifecycleInput::ReconcileAttentionWeighing {
        expected_revision: reconciliation.expected_binding_revision,
        item_revision: scene.item_revision,
        fenced_item_revision: reconciliation.fenced_item_revision,
        offered_starts: reconciliation.offered_starts,
        grant: reconciliation.grant,
        scope: reconciliation.scope,
        continuity_carried: scene.continuity_carried,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        record_names_binding: scene.evidence.record_names_binding,
        acknowledges_incomplete_end: reconciliation.acknowledges_incomplete_end,
    }
}

/// One record the machine would take a reconciliation on, as one snapshot
/// read it: what a reconciliation of it names (the binding's revision, the
/// item's revision as the fence, the record's count), the record's value
/// and epoch beside the ledger's, and the machine's weighing verdict for
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionRecordAwaiting {
    pub(crate) binding_id: WorkAttentionBindingId,
    pub(crate) binding_revision: u64,
    pub(crate) binding_status: WorkAttentionStatus,
    pub(crate) item_id: WorkItemId,
    pub(crate) item_revision: u64,
    pub(crate) starts: u64,
    pub(crate) record: attention_dsl::AttentionWeighingRecord,
    pub(crate) record_epoch: u64,
    pub(crate) ledger_epoch: u64,
    pub(crate) verdict: attention_dsl::AttentionWeighingVerdict,
}

/// One namespace that holds ledger rows, with how many it holds and how
/// many of them no reconciliation can take: the binding or its item is
/// gone, or the row names another item or target than its binding's. Those
/// rows are in no list of records that await a reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionLedgerNamespace {
    pub(crate) realm_id: String,
    pub(crate) namespace: WorkNamespace,
    pub(crate) rows: u64,
    pub(crate) unreachable_rows: u64,
}

/// Count one row into the listing of namespaces. The rows arrive in the
/// order of their realm and namespace.
fn count_ledger_row(
    listed: &mut Vec<AttentionLedgerNamespace>,
    realm_id: &str,
    namespace: &WorkNamespace,
    reachable: bool,
) {
    let same = listed
        .last()
        .is_some_and(|last| last.realm_id == realm_id && &last.namespace == namespace);
    if !same {
        listed.push(AttentionLedgerNamespace {
            realm_id: realm_id.to_string(),
            namespace: namespace.clone(),
            rows: 0,
            unreachable_rows: 0,
        });
    }
    if let Some(last) = listed.last_mut() {
        last.rows += 1;
        if !reachable {
            last.unreachable_rows += 1;
        }
    }
}

/// Whether a record awaits a reconciliation under `scope`: the machine's
/// own reconciliation arm is asked, as a dry run on a copy of the record,
/// with a grant, the binding's revision, the item's revision as the fence
/// and the record's own count. Nothing here says which records qualify:
/// the arm's guards do. A record the machine takes is returned with the
/// machine's weighing verdict for it.
fn record_awaiting(
    scene: &WeighingScene,
    scope: attention_dsl::AttentionReconciliationScope,
) -> Result<Option<AttentionRecordAwaiting>, WorkGraphError> {
    let binding = &scene.binding;
    let dry_run = AttentionReconciliation {
        expected_binding_revision: binding.machine_state.revision,
        fenced_item_revision: scene.item_revision,
        offered_starts: scene.weighing.starts,
        grant: attention_dsl::AttentionReconciliationGrant::HostOperator,
        scope,
        acknowledges_incomplete_end: false,
        principal: String::new(),
        reason: String::new(),
    };
    match apply_weighing(binding, scene.weighing, reconcile_input(scene, &dry_run)) {
        Ok(_) => {}
        // The machine's own refusal of the input: the record does not await
        // a reconciliation under this scope.
        Err(
            WeighingRefusal::GuardRejected { .. } | WeighingRefusal::NoMatchingTransition { .. },
        ) => {
            return Ok(None);
        }
        // Anything else (a stored state the machine cannot recover, for
        // one) says nothing about the record: the read fails, it does not
        // leave the record out.
        Err(other) => {
            return Err(WorkGraphError::Store(format!(
                "attention binding {} could not be asked whether its record awaits a reconciliation: {other:?}",
                binding.binding_id
            )));
        }
    }
    Ok(Some(AttentionRecordAwaiting {
        binding_id: binding.binding_id.clone(),
        binding_revision: binding.machine_state.revision,
        binding_status: binding.status.clone(),
        item_id: binding.work_ref.item_id.clone(),
        item_revision: scene.item_revision,
        starts: scene.weighing.starts,
        record: scene.weighing.record,
        record_epoch: scene.evidence.record_epoch,
        ledger_epoch: scene.evidence.ledger_epoch,
        verdict: classify_weighing(scene, scene.weighing, true)?,
    }))
}

/// The reconciliation: the attributed act that takes a record out of
/// "started" or "unresolved", or a record of an older ledger epoch or ahead
/// of its item whatever its value, and leaves it baselined at the item's
/// revision, its count kept, in a row of the ledger's current epoch. It
/// reaches only the reconciliation arms, so it cannot record a start, and
/// it asks no claim. The machine refuses it with no grant, with a fence
/// that is not the item's revision, for another attempt than the record's,
/// on a row that names another binding, and on a record the ledger's
/// evidence carries that is neither started nor unresolved. An act with no
/// principal or no reason is refused here, before the machine is asked: it
/// would leave a receipt that names nobody. Nothing else reconciles: not a
/// replacement, not a stop, not a released claim. It also takes a record
/// whose start ended incomplete, named singly, and leaves it baselined
/// with its marker kept. An act that says it acknowledges an incomplete
/// end goes to the two acknowledging arms instead: see
/// `AttentionReconciliation::acknowledges_incomplete_end`.
fn reconcile_in(
    scene: &WeighingScene,
    reconciliation: &AttentionReconciliation,
    now: DateTime<Utc>,
) -> Result<(AttentionWeighing, AttentionReconciliationReceipt), AttentionLedgerError> {
    if reconciliation.principal.trim().is_empty() {
        return Err(WorkGraphError::InvalidInput(
            "an attention reconciliation requires a non-empty principal".to_string(),
        )
        .into());
    }
    if reconciliation.reason.trim().is_empty() {
        return Err(WorkGraphError::InvalidInput(
            "an attention reconciliation requires a non-empty reason".to_string(),
        )
        .into());
    }
    let binding = &scene.binding;
    let (reconciled, transition) = apply_weighing(
        binding,
        scene.weighing,
        reconcile_input(scene, reconciliation),
    )
    .map_err(|refusal| machine_refused("the reconciliation", refusal))?;
    // Whether the act acknowledged an incomplete end, of which start, and
    // which marked write it kept owed is the machine's word: its effect,
    // never the caller's argument and never read back from the record.
    let mut acknowledged_incomplete_end_starts = 0;
    let mut kept_marked_item_revision = 0;
    for effect in transition.effects() {
        if let attention_dsl::WorkAttentionLifecycleEffect::AttentionIncompleteEndAcknowledged {
            starts,
            kept_marked_item_revision: kept,
        } = effect
        {
            acknowledged_incomplete_end_starts = *starts;
            kept_marked_item_revision = *kept;
        }
        // The machine did not take the acknowledgment: a later start is
        // outstanding. Nothing is written and no receipt is left.
        if let attention_dsl::WorkAttentionLifecycleEffect::AttentionIncompleteEndAcknowledgmentDeferred {
            outstanding_starts,
        } = effect
        {
            return Err(AttentionLedgerError::AcknowledgmentAwaitsALaterStart {
                outstanding_starts: *outstanding_starts,
            });
        }
    }
    Ok((
        reconciled,
        AttentionReconciliationReceipt {
            binding_id: binding.binding_id.as_str().to_string(),
            item_id: binding.work_ref.item_id.as_str().to_string(),
            item_revision: scene.item_revision,
            starts: scene.weighing.starts,
            reconciled_from: scene.weighing.record,
            acknowledged_incomplete_end_starts,
            kept_marked_item_revision,
            principal: reconciliation.principal.clone(),
            reason: reconciliation.reason.clone(),
            at: now,
        },
    ))
}

/// The row a write leaves: the record with the row's identity kept, the
/// ledger's epoch, and the row's revision raised by one.
fn next_row(
    binding: &WorkAttentionBinding,
    previous: Option<&AttentionLedgerRow>,
    weighing: AttentionWeighing,
    ledger_epoch: u64,
) -> AttentionLedgerRow {
    next_row_written_by(binding, previous, weighing, ledger_epoch, None)
}

/// The row a mark leaves: `next_row`, with the name of the mark's writer
/// when it names one. The name follows the machine's marked revision and
/// nothing else: a record with no mark names nobody; a mark the machine
/// moved names the writer of the mark that moved it; a mark the machine
/// left where it was keeps the name it had.
fn next_row_written_by(
    binding: &WorkAttentionBinding,
    previous: Option<&AttentionLedgerRow>,
    weighing: AttentionWeighing,
    ledger_epoch: u64,
    writer: Option<&AttentionWriter>,
) -> AttentionLedgerRow {
    let marked_by = if weighing.marked_item_revision == 0 {
        None
    } else {
        match previous {
            Some(previous)
                if previous.weighing.marked_item_revision == weighing.marked_item_revision =>
            {
                previous.marked_by.clone()
            }
            _ => writer.cloned(),
        }
    };
    match previous {
        Some(previous) => AttentionLedgerRow {
            weighing,
            item_id: previous.item_id.clone(),
            target_key: previous.target_key.clone(),
            epoch: ledger_epoch,
            row_revision: previous.row_revision + 1,
            marked_by,
        },
        None => AttentionLedgerRow {
            weighing,
            item_id: binding.work_ref.item_id.as_str().to_string(),
            target_key: binding.target.target_key(),
            epoch: ledger_epoch,
            row_revision: 1,
            marked_by,
        },
    }
}

/// Whether a prune must leave a terminal binding: its ledger row holds a
/// start with no end, a start that ended incomplete or an unresolved
/// record, carries the marker of an incomplete end nobody acknowledged,
/// or is of another epoch than
/// the ledger's. Only a completion, a withdrawal or a reconciliation takes
/// such a record on, the acknowledgment among them, and each reads the
/// binding; without it the record could leave by no act and the marker be
/// cleared by none. A binding whose row is settled and carries no marker
/// is pruned as before, and its row stays.
pub(super) fn row_keeps_its_binding(row: &AttentionLedgerRow, ledger_epoch: u64) -> bool {
    row.epoch != ledger_epoch
        || row.weighing.incomplete_end_starts != 0
        || matches!(
            row.weighing.record,
            attention_dsl::AttentionWeighingRecord::Started
                | attention_dsl::AttentionWeighingRecord::Unresolved
                | attention_dsl::AttentionWeighingRecord::EndedIncomplete
        )
}

/// The record of the binding a new one replaces, read from the item's
/// ledger rows by the replaced binding's id: a raw observation, handed to
/// the machine with the replacement's first record.
fn replaced_record_among(
    rows: &[(String, Option<AttentionLedgerRow>)],
    replaces: Option<&WorkAttentionBindingId>,
) -> Option<AttentionWeighing> {
    let replaces = replaces?;
    rows.iter()
        .find(|(binding_id, _)| binding_id.as_str() == replaces.as_str())
        .and_then(|(_, row)| row.as_ref().map(|row| row.weighing))
}

/// The first record of a binding, as the machine writes it. Its members are
/// private to this module: only `mint_first_record` and
/// `mint_first_record_created_by` make one, and
/// `first_ledger_row` derives it again before the row is built, so a first
/// row is never anything but the machine's own initialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttentionFirstRecord {
    weighing: AttentionWeighing,
    origin: attention_dsl::AttentionWeighingOrigin,
    item_revision: u64,
    creator: AttentionBindingCreator,
    replaced: Option<AttentionWeighing>,
}

/// The first record of a binding whose creating act did not say who made
/// it. Nothing is owed by such a creation. No creating path of this module
/// calls it: it is the entry for an act that gives a record to a binding
/// which already exists (the adoption of bindings older than the ledger).
fn mint_first_record(
    binding: &WorkAttentionBinding,
    item_revision: u64,
    origin: attention_dsl::AttentionWeighingOrigin,
) -> Result<AttentionFirstRecord, WorkGraphError> {
    mint_first_record_created_by(
        binding,
        item_revision,
        origin,
        AttentionBindingCreator::NotStated,
        None,
    )
}

/// The first record of a binding, with who made it as the creating act
/// said. The creator and the binding's mode go to the machine as they are:
/// whether the creation owes a turn is the machine's to say. `replaced` is
/// the record of the binding this one replaces, as its ledger row holds it
/// in the same transaction, and `None` when nothing is replaced or the
/// replaced binding has no row: a turn it was owed and never started passes
/// to the replacement, by the machine.
fn mint_first_record_created_by(
    binding: &WorkAttentionBinding,
    item_revision: u64,
    origin: attention_dsl::AttentionWeighingOrigin,
    creator: AttentionBindingCreator,
    replaced: Option<AttentionWeighing>,
) -> Result<AttentionFirstRecord, WorkGraphError> {
    let (weighing, _) = apply_weighing(
        binding,
        AttentionWeighing::default(),
        attention_dsl::WorkAttentionLifecycleInput::InitializeAttentionWeighing {
            origin,
            item_revision,
            creator: match creator {
                AttentionBindingCreator::NotStated => {
                    attention_dsl::AttentionBindingCreator::NotStated
                }
                AttentionBindingCreator::Target => attention_dsl::AttentionBindingCreator::Target,
                AttentionBindingCreator::AnotherThanTheTarget => {
                    attention_dsl::AttentionBindingCreator::AnotherThanTheTarget
                }
            },
            mode: match binding.mode {
                WorkAttentionMode::Pursue => attention_dsl::WorkAttentionMode::Pursue,
                WorkAttentionMode::Coordinate => attention_dsl::WorkAttentionMode::Coordinate,
                WorkAttentionMode::Review => attention_dsl::WorkAttentionMode::Review,
                WorkAttentionMode::Falsify => attention_dsl::WorkAttentionMode::Falsify,
                WorkAttentionMode::Judge => attention_dsl::WorkAttentionMode::Judge,
                WorkAttentionMode::Observe => attention_dsl::WorkAttentionMode::Observe,
            },
            replaced_record: replaced.map(|record| record.record).unwrap_or_default(),
            replaced_weighed_item_revision: replaced
                .map(|record| record.weighed_item_revision)
                .unwrap_or(0),
        },
    )
    .map_err(|refusal| refused(binding, "its first weighing record", &refusal))?;
    Ok(AttentionFirstRecord {
        weighing,
        origin,
        item_revision,
        creator,
        replaced,
    })
}

fn first_ledger_row(
    binding: &WorkAttentionBinding,
    first: AttentionFirstRecord,
    ledger_epoch: u64,
) -> Result<AttentionLedgerRow, WorkGraphError> {
    let derived = mint_first_record_created_by(
        binding,
        first.item_revision,
        first.origin,
        first.creator,
        first.replaced,
    )?;
    if derived != first {
        return Err(WorkGraphError::Store(format!(
            "the first weighing record of attention binding {} is not the machine's initialization",
            binding.binding_id
        )));
    }
    Ok(next_row(binding, None, first.weighing, ledger_epoch))
}

/// What the creating act says of itself, beside the rows: whether it
/// re-creates an earlier goal, and whether the item existed before the
/// ledger did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BindingCreation {
    recreated: bool,
    item_older_than_ledger: bool,
}

/// Which fact the store holds when a binding of `item` is created: whether
/// any ledger row of the item, or any other binding of it, leaves a start
/// unresolved. `rows` are the item's ledger rows by binding id, whatever
/// their binding's target or phase and whether their binding still exists; a
/// row that cannot be read is `None`. `bindings` are the item's other
/// bindings. A row at "started" or "unresolved", a row whose start ended
/// incomplete (its work was started, so it is never "owed, never started",
/// whoever makes the replacement), a row that carries the marker of an
/// incomplete end nobody acknowledged, whatever its record has become since
/// (the end is the same fact beside a reconciled or weighed record: a
/// binding made in its place is no new instruction that lifts the caution),
/// a row of another epoch, a
/// row ahead of the item, a row whose target is not its binding's, a row
/// that cannot be read and a binding with no row each leave one. So does a
/// re-creation, whatever the rows say, and an item that is older than the
/// ledger and has no row at all.
fn origin_for_new_binding(
    item: &WorkItem,
    ledger_epoch: u64,
    rows: &[(String, Option<AttentionLedgerRow>)],
    bindings: &[WorkAttentionBinding],
    creation: BindingCreation,
) -> attention_dsl::AttentionWeighingOrigin {
    // A re-creation never clears an attempt nobody accounted for, and an
    // item older than the ledger with no row has a history the ledger never
    // saw: missing rows are not proof that nothing was started.
    if creation.recreated || (creation.item_older_than_ledger && rows.is_empty()) {
        return attention_dsl::AttentionWeighingOrigin::EarlierStartUnresolved;
    }
    let row_unresolved = rows.iter().any(|(binding_id, row)| match row {
        None => true,
        Some(row) => {
            matches!(
                row.weighing.record,
                attention_dsl::AttentionWeighingRecord::Started
                    | attention_dsl::AttentionWeighingRecord::Unresolved
                    | attention_dsl::AttentionWeighingRecord::EndedIncomplete
            ) || row.weighing.incomplete_end_starts != 0
                || row.epoch != ledger_epoch
                || row.weighing.weighed_item_revision > item.revision
                || bindings
                    .iter()
                    .find(|binding| binding.binding_id.as_str() == binding_id.as_str())
                    .is_some_and(|binding| binding.target.target_key() != row.target_key)
        }
    });
    let binding_without_row = bindings.iter().any(|binding| {
        !rows
            .iter()
            .any(|(binding_id, _)| binding_id.as_str() == binding.binding_id.as_str())
    });
    if row_unresolved || binding_without_row {
        attention_dsl::AttentionWeighingOrigin::EarlierStartUnresolved
    } else {
        attention_dsl::AttentionWeighingOrigin::BindingCreated
    }
}

/// The memory store's ledger as the witness reads it, under the store's lock.
struct MemoryLedgerView<'a> {
    state: &'a MemoryWorkGraphState,
}

impl AttentionLedgerView for MemoryLedgerView<'_> {
    fn head(&self) -> AttentionLedgerHeadFacts {
        AttentionLedgerHeadFacts {
            store_identity: self.state.attention_ledger_identity.clone(),
            epoch: self.state.attention_ledger_epoch.unwrap_or(0),
            committed_starts: self.state.attention_ledger_committed_starts,
            committed_resolutions: self.state.attention_ledger_committed_resolutions,
            enrolled: self.state.attention_ledger_enrolled,
        }
    }

    fn binding_starts(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Option<u64> {
        self.state
            .attention_weighing
            .get(&attention_key(realm_id, namespace, binding_id))
            .map(|row| row.weighing.starts)
    }
}

/// One reading of the memory store for a binding: its key, the scene, its
/// ledger row and the ledger's epoch.
struct WeighingReading {
    key: WeighingKey,
    scene: WeighingScene,
    row: Option<AttentionLedgerRow>,
    ledger_epoch: u64,
}

impl MemoryWorkGraphState {
    /// One reading of a binding, its item and its ledger row.
    fn weighing_reading(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        now: DateTime<Utc>,
    ) -> Result<WeighingReading, AttentionLedgerError> {
        let ledger_epoch = self
            .attention_ledger_epoch
            .ok_or(AttentionLedgerError::NoLedger)?;
        self.weighing_reading_at(realm_id, namespace, binding_id, now, ledger_epoch)
    }

    /// One reading of a binding and its item under a given ledger epoch.
    fn weighing_reading_at(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        now: DateTime<Utc>,
        ledger_epoch: u64,
    ) -> Result<WeighingReading, AttentionLedgerError> {
        let key = attention_key(realm_id, namespace, binding_id);
        let binding =
            self.attention
                .get(&key)
                .ok_or_else(|| WorkGraphError::AttentionNotFound {
                    realm_id: realm_id.to_string(),
                    namespace: namespace.clone(),
                    binding_id: binding_id.clone(),
                })?;
        let work_ref = &binding.work_ref;
        let item = self
            .items
            .get(&item_key(
                &work_ref.realm_id,
                &work_ref.namespace,
                &work_ref.item_id,
            ))
            .ok_or_else(|| WorkGraphError::NotFound {
                realm_id: work_ref.realm_id.clone(),
                namespace: work_ref.namespace.clone(),
                id: work_ref.item_id.clone(),
            })?;
        let row = self.attention_weighing.get(&key).cloned();
        let handover_target = row.as_ref().and_then(|row| {
            self.attention_handover_targets
                .get(&(key.clone(), row.weighing.starts))
                .cloned()
        });
        let scene = weighing_scene(binding, item, row.as_ref(), ledger_epoch, now)?
            .with_handover_target(handover_target);
        Ok(WeighingReading {
            key,
            scene,
            row,
            ledger_epoch,
        })
    }

    /// The first ledger row of a binding that is being created, or `None`
    /// when this store has no ledger. It reads and writes nothing else: the
    /// creating method inserts the row with the binding. It never fails the
    /// creating act: a first record that cannot be made is not written, and
    /// the binding then has no record.
    pub(super) fn first_attention_ledger_row(
        &self,
        attention: &WorkAttentionBinding,
        item: &WorkItem,
        recreated: bool,
        creator: AttentionBindingCreator,
        replaces: Option<&WorkAttentionBindingId>,
    ) -> Option<AttentionLedgerRow> {
        let ledger_epoch = self.attention_ledger_epoch?;
        let creation = BindingCreation {
            recreated,
            item_older_than_ledger: self.attention_older_items.contains(&item_key(
                &item.realm_id,
                &item.namespace,
                &item.id,
            )),
        };
        let rows = self
            .attention_weighing
            .iter()
            .filter(|((realm_id, namespace, _), row)| {
                realm_id == &item.realm_id
                    && namespace == &item.namespace
                    && row.item_id == item.id.as_str()
            })
            .map(|((_, _, binding_id), row)| (binding_id.as_str().to_string(), Some(row.clone())))
            .collect::<Vec<_>>();
        let bindings = self
            .attention
            .values()
            .filter(|binding| {
                binding.work_ref.realm_id == item.realm_id
                    && binding.work_ref.namespace == item.namespace
                    && binding.work_ref.item_id == item.id
                    && binding.binding_id != attention.binding_id
            })
            .cloned()
            .collect::<Vec<_>>();
        let origin = origin_for_new_binding(item, ledger_epoch, &rows, &bindings, creation);
        let replaced = replaced_record_among(&rows, replaces);
        match mint_first_record_created_by(attention, item.revision, origin, creator, replaced)
            .and_then(|first| first_ledger_row(attention, first, ledger_epoch))
        {
            Ok(row) => Some(row),
            Err(error) => {
                tracing::warn!(
                    binding_id = %attention.binding_id,
                    %error,
                    "the first weighing record of a new attention binding was not made; the binding has no weighing record"
                );
                None
            }
        }
    }

    /// The continuity observation of a decision: the witness this store
    /// holds, read with the ledger as it stands under the store's lock, and
    /// the ledger's own two counts. A store with no witness names nothing.
    fn observe_continuity(&self) -> ContinuityObservation {
        let reading = match &self.attention_continuity_witness {
            Some(witness) => witness.reading(&MemoryLedgerView { state: self }),
            None => AttentionContinuityReading::names_nothing(),
        };
        ContinuityObservation {
            reading,
            ledger_starts: self.attention_ledger_committed_starts,
            ledger_resolutions: self.attention_ledger_committed_resolutions,
        }
    }

    /// On an enrolled ledger a resolution, and the ask whether an attempt
    /// may be handed over again, are the witness holder's.
    /// The records of one namespace the machine would take a reconciliation
    /// on under `scope`, in the order of their binding ids: one snapshot
    /// under the store's lock, writing nothing. The witness is read with
    /// the reading that settles nothing. A ledger the witness does not
    /// carry lists nothing and says so; a row whose binding or item is
    /// gone is no act's to reconcile and is left out.
    fn attention_records_awaiting_reconciliation(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        scope: attention_dsl::AttentionReconciliationScope,
        now: DateTime<Utc>,
    ) -> Result<Vec<AttentionRecordAwaiting>, AttentionLedgerError> {
        let (ledger_epoch, continuity) = self.carried_continuity_for_a_read()?;
        let mut binding_ids: Vec<&WorkAttentionBindingId> = self
            .attention_weighing
            .keys()
            .filter(|(row_realm, row_namespace, _)| {
                row_realm == realm_id && row_namespace == namespace
            })
            .map(|(_, _, binding_id)| binding_id)
            .collect();
        binding_ids.sort();
        let mut awaiting = Vec::new();
        for binding_id in binding_ids {
            let scene = match self.weighing_reading_at(
                realm_id,
                namespace,
                binding_id,
                now,
                ledger_epoch,
            ) {
                Ok(reading) => reading.scene,
                Err(AttentionLedgerError::Store(error))
                    if matches!(
                        *error,
                        WorkGraphError::AttentionNotFound { .. } | WorkGraphError::NotFound { .. }
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            let scene = scene.with_continuity(continuity)?;
            if !scene.continuity_carried {
                return Err(AttentionLedgerError::ContinuityNotCarried);
            }
            if let Some(record) = record_awaiting(&scene, scope)? {
                awaiting.push(record);
            }
        }
        Ok(awaiting)
    }

    /// One settling reading of the witness, for a host's start, with
    /// nothing written to the ledger. A witness that was told of a resolution
    /// and has not counted it (a process killed between the ledger's commit
    /// and the witness's count) is settled by the next decision, attempt ask
    /// or resolution; where no such act comes, the reads of the ledger's
    /// records would answer "not settled yet" for good. A host calls this once
    /// at its start, after it gave the store its witness. The witness is read
    /// inside the store's write serialization, as in every act, and the answer
    /// is the machine's: whether the witness carries the ledger now.
    fn settle_attention_continuity(&self) -> Result<bool, AttentionLedgerError> {
        let ledger_epoch = self
            .attention_ledger_epoch
            .ok_or(AttentionLedgerError::NoLedger)?;
        self.resolution_needs_the_witness()?;
        Ok(ledger_continuity_carried(
            self.observe_continuity(),
            ledger_epoch,
        )?)
    }

    /// The head of a read of the ledger's records: the ledger's epoch and
    /// the continuity observation, taken with the witness's reading that
    /// settles nothing. Refused typed before any row: no ledger, a handle
    /// with no witness on an enrolled ledger, a witness that holds a
    /// resolution it has not counted yet, and a ledger the machine says
    /// the witness does not carry.
    fn carried_continuity_for_a_read(
        &self,
    ) -> Result<(u64, ContinuityObservation), AttentionLedgerError> {
        let ledger_epoch = self
            .attention_ledger_epoch
            .ok_or(AttentionLedgerError::NoLedger)?;
        self.resolution_needs_the_witness()?;
        let reading = match &self.attention_continuity_witness {
            Some(witness) => witness.observed_reading(&MemoryLedgerView { state: self }),
            None => AttentionContinuityReading::names_nothing(),
        };
        let continuity = ContinuityObservation {
            reading,
            ledger_starts: self.attention_ledger_committed_starts,
            ledger_resolutions: self.attention_ledger_committed_resolutions,
        };
        if continuity.reading.not_settled_yet_at(ledger_epoch) {
            return Err(AttentionLedgerError::AnnouncementOutstanding);
        }
        if !ledger_continuity_carried(continuity, ledger_epoch)? {
            return Err(AttentionLedgerError::ContinuityNotCarried);
        }
        Ok((ledger_epoch, continuity))
    }

    /// The namespaces that hold ledger rows, in the order of their realm
    /// and namespace, each with its count of rows and of rows no
    /// reconciliation can take. One snapshot under the store's lock,
    /// writing nothing; refused as reading the records is.
    fn attention_ledger_namespaces(
        &self,
    ) -> Result<Vec<AttentionLedgerNamespace>, AttentionLedgerError> {
        self.carried_continuity_for_a_read()?;
        let mut keys: Vec<&WeighingKey> = self.attention_weighing.keys().collect();
        keys.sort();
        let mut listed = Vec::new();
        for key in keys {
            let (realm_id, namespace, _) = key;
            let reachable = match (self.attention.get(key), self.attention_weighing.get(key)) {
                (Some(binding), Some(row)) => {
                    let work_ref = &binding.work_ref;
                    self.items.contains_key(&item_key(
                        &work_ref.realm_id,
                        &work_ref.namespace,
                        &work_ref.item_id,
                    )) && row_names_binding(&row.item_id, &row.target_key, binding)
                }
                _ => false,
            };
            count_ledger_row(&mut listed, realm_id, namespace, reachable);
        }
        Ok(listed)
    }

    fn resolution_needs_the_witness(&self) -> Result<(), AttentionLedgerError> {
        if self.attention_ledger_enrolled && self.attention_continuity_witness.is_none() {
            Err(AttentionLedgerError::WitnessNotHeld)
        } else {
            Ok(())
        }
    }

    /// A completion, a withdrawal or a reconciliation is about to be
    /// written: the witness is told first. Its refusal means the resolution
    /// is not recorded.
    fn attention_resolution_intended(&self) -> Result<(), AttentionLedgerError> {
        if let Some(witness) = &self.attention_continuity_witness {
            witness
                .intend_resolution(self.attention_ledger_committed_resolutions + 1)
                .map_err(witness_refused)?;
        }
        Ok(())
    }

    /// The resolution was written: the ledger's count of resolutions rises
    /// and the witness is told. Its refusal undoes nothing.
    fn attention_resolution_committed(&mut self) {
        self.attention_ledger_committed_resolutions += 1;
        if let Some(witness) = &self.attention_continuity_witness
            && let Err(detail) =
                witness.resolutions_committed(self.attention_ledger_committed_resolutions)
        {
            tracing::warn!(
                %detail,
                "the continuity witness did not take a committed resolution: a count it could not write is found at its next reading, a count it never heard announced unseats it"
            );
        }
    }

    fn mark_attention_unweighed(
        &mut self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
        written_by: AttentionWriteAttribution,
        now: DateTime<Utc>,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let WeighingReading {
            key,
            scene,
            row,
            ledger_epoch,
        } = self.weighing_reading(realm_id, namespace, binding_id, now)?;
        let marked = mark_in(&scene, expected_binding_revision, &written_by)?;
        self.attention_weighing.insert(
            key,
            next_row_written_by(
                &scene.binding,
                row.as_ref(),
                marked,
                ledger_epoch,
                written_by.writer(),
            ),
        );
        Ok(marked)
    }

    /// The marks of an item write in the memory store, and the move of the
    /// writer's own records, read before the write is applied and under
    /// the one lock the write holds: see `mark_in_item_write_transaction`,
    /// whose rules are these. `item` is the item as the write leaves it,
    /// `previous_item_revision` the revision the write found it at, and
    /// `updated` the bindings the same write rewrites, as it leaves them.
    /// Nothing is changed here: the write applies the answer with
    /// `apply_item_write_marks` after its own changes, so a mark or a move
    /// that cannot be made leaves the store as it was, with neither the
    /// write nor any row of it.
    pub(super) fn item_write_marks(
        &self,
        item: &WorkItem,
        previous_item_revision: u64,
        updated: &[&WorkAttentionBinding],
        written_by: &AttentionItemWriteMark,
    ) -> Result<AttentionItemWriteMarks, AttentionMarkedWriteError> {
        let mut marks = AttentionItemWriteMarks::default();
        let writers_sessions = written_by.writers_sessions.as_slice();
        let Some((written_by, now)) = &written_by.mark else {
            return Ok(marks);
        };
        if self.attention_continuity_witness.is_none() {
            return Ok(marks);
        }
        let Some(ledger_epoch) = self.attention_ledger_epoch else {
            return Ok(marks);
        };
        // The item's bindings as this write leaves them.
        let as_written = |key: &WeighingKey| {
            updated
                .iter()
                .copied()
                .find(|binding| binding.binding_id == key.2)
                .or_else(|| self.attention.get(key))
        };
        let of_the_item = |key: &WeighingKey, row: &AttentionLedgerRow| {
            let (realm_id, namespace, _) = key;
            *realm_id == item.realm_id
                && *namespace == item.namespace
                && row.item_id == item.id.as_str()
        };
        for (key, row) in &self.attention_weighing {
            if !of_the_item(key, row) {
                continue;
            }
            // The binding was removed: its row is moved and marked by
            // nothing.
            let Some(binding) = as_written(key) else {
                continue;
            };
            let next = if record_is_the_writers_own(binding, written_by, writers_sessions)? {
                // The writer's own record moves with its write, whatever
                // the mode of its binding, and is never marked by it.
                moved_row_for_own_write(
                    binding,
                    item,
                    previous_item_revision,
                    row,
                    ledger_epoch,
                    *now,
                )?
            } else {
                // Every named writer is another for every other record.
                mark_row_for_item_write(binding, item, row, ledger_epoch, written_by, *now)?
            };
            if let Some(next) = next {
                marks.0.push((key.clone(), next));
            }
        }
        Ok(marks)
    }

    /// Write the marks `item_write_marks` answered, with the write they
    /// belong to.
    pub(super) fn apply_item_write_marks(&mut self, marks: AttentionItemWriteMarks) {
        for (key, next) in marks.0 {
            self.attention_weighing.insert(key, next);
        }
    }

    fn decide_attention_turn_start(
        &mut self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        offer: AttentionTurnStartOffer,
        now: DateTime<Utc>,
    ) -> Result<AttentionTurnStartDecision, AttentionLedgerError> {
        if self.attention_ledger_epoch.is_none() && !offer.turn_starts_enabled {
            // No ledger and the host's switch off: the machine's answer
            // needs no ledger fact (opted out for an Active binding, not
            // active for any other), and nothing is read from or written
            // to a ledger. With the switch on, a store with no ledger
            // answers `NoLedger` below.
            let reading = self.weighing_reading_at(realm_id, namespace, binding_id, now, 0)?;
            return Ok(decide_in(&reading.scene, &offer)?.0);
        }
        let WeighingReading {
            key,
            scene,
            row,
            ledger_epoch,
        } = self.weighing_reading(realm_id, namespace, binding_id, now)?;
        let scene = scene.with_continuity(self.observe_continuity())?;
        let (decision, written) = decide_in(&scene, &offer)?;
        if let Some(weighing) = written {
            let witness = self.attention_continuity_witness.clone();
            let mut started = None;
            if weighing.starts > scene.weighing.starts {
                let starts_after = self.attention_ledger_committed_starts + 1;
                let attempt = AttentionAttemptId {
                    realm_id: realm_id.to_string(),
                    namespace: namespace.clone(),
                    binding_id: binding_id.clone(),
                    starts: weighing.starts,
                };
                // The witness is told of the start before it is recorded.
                if let Some(witness) = &witness {
                    witness
                        .intend_start(&attempt, starts_after)
                        .map_err(witness_refused)?;
                }
                self.attention_ledger_committed_starts = starts_after;
                // The target the turn will be handed to is kept with the
                // start.
                self.attention_handover_targets
                    .insert((key.clone(), weighing.starts), offer.handover_target);
                started = Some((attempt, starts_after));
            }
            self.attention_weighing.insert(
                key,
                next_row(&scene.binding, row.as_ref(), weighing, ledger_epoch),
            );
            // And of the record once it stands: on its refusal the caller
            // gets an error and hands nothing over.
            if let (Some(witness), Some((attempt, starts_after))) = (&witness, started) {
                witness
                    .start_committed(&attempt, starts_after)
                    .map_err(witness_refused)?;
            }
        }
        Ok(decision)
    }

    /// Whether one attempt may be handed over again: see
    /// `classify_attempt`. It writes nothing to the ledger; the witness is
    /// read as a decision reads it.
    fn classify_attention_attempt(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        ask: &AttentionAttemptAsk,
        now: DateTime<Utc>,
    ) -> Result<AttentionAttemptReading, AttentionLedgerError> {
        self.resolution_needs_the_witness()?;
        let WeighingReading { scene, .. } =
            self.weighing_reading(realm_id, namespace, binding_id, now)?;
        let scene = scene.with_continuity(self.observe_continuity())?;
        Ok(classify_attempt(&scene, ask)?)
    }

    fn complete_attention_turn(
        &mut self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
        weighed_through_item_revision: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        // The completion asks no claim, so the clock it is read at decides
        // nothing.
        let now = Utc::now();
        let WeighingReading {
            key,
            scene,
            row,
            ledger_epoch,
        } = self.weighing_reading(realm_id, namespace, binding_id, now)?;
        self.resolution_needs_the_witness()?;
        let scene = scene.with_continuity(self.observe_continuity())?;
        let weighed = complete_in(
            &scene,
            item_revision,
            offered_starts,
            weighed_through_item_revision,
        )?;
        self.attention_resolution_intended()?;
        self.attention_weighing.insert(
            key,
            next_row(&scene.binding, row.as_ref(), weighed, ledger_epoch),
        );
        self.attention_resolution_committed();
        Ok(weighed)
    }

    fn withdraw_attention_turn_start(
        &mut self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        // The withdrawal asks no claim either.
        let now = Utc::now();
        let WeighingReading {
            key,
            scene,
            row,
            ledger_epoch,
        } = self.weighing_reading(realm_id, namespace, binding_id, now)?;
        self.resolution_needs_the_witness()?;
        let scene = scene.with_continuity(self.observe_continuity())?;
        let withdrawn = withdraw_in(&scene, item_revision, offered_starts)?;
        self.attention_resolution_intended()?;
        self.attention_weighing.insert(
            key,
            next_row(&scene.binding, row.as_ref(), withdrawn, ledger_epoch),
        );
        self.attention_resolution_committed();
        Ok(withdrawn)
    }

    fn record_attention_turn_ended(
        &mut self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        end: &AttentionTurnEnd,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        // The end of a run asks no claim either.
        let now = Utc::now();
        let WeighingReading {
            key,
            scene,
            row,
            ledger_epoch,
        } = self.weighing_reading(realm_id, namespace, binding_id, now)?;
        self.resolution_needs_the_witness()?;
        let scene = scene.with_continuity(self.observe_continuity())?;
        let ended = end_turn_in(&scene, end)?;
        // The incomplete end is a resolution: announced before the ledger
        // writes it, counted after.
        self.attention_resolution_intended()?;
        self.attention_weighing.insert(
            key,
            next_row(&scene.binding, row.as_ref(), ended, ledger_epoch),
        );
        self.attention_resolution_committed();
        Ok(ended)
    }

    fn reconcile_attention_weighing(
        &mut self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        reconciliation: &AttentionReconciliation,
        now: DateTime<Utc>,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let WeighingReading {
            key,
            scene,
            row,
            ledger_epoch,
        } = self.weighing_reading(realm_id, namespace, binding_id, now)?;
        self.resolution_needs_the_witness()?;
        let scene = scene.with_continuity(self.observe_continuity())?;
        let (reconciled, receipt) = reconcile_in(&scene, reconciliation, now)?;
        self.attention_resolution_intended()?;
        self.attention_weighing.insert(
            key,
            next_row(&scene.binding, row.as_ref(), reconciled, ledger_epoch),
        );
        self.attention_reconciliations.push(receipt);
        self.attention_resolution_committed();
        Ok(reconciled)
    }
}

/// The store's clock is read under the store's lock, so the observation is
/// never older than the start it decides.
impl MemoryWorkGraphStore {
    /// Give this store its weighing ledger, once. The creation is one act
    /// under the store's lock: it mints the ledger's identity, enrolls the
    /// witness this store holds for that identity, and only then lets the
    /// ledger be. A store that holds no witness, or whose witness refuses,
    /// gets its ledger closed. An existing ledger is left as it is.
    pub(crate) async fn ensure_attention_weighing_ledger(&self) -> AttentionLedgerCreation {
        let mut guard = self.inner.write().await;
        if guard.attention_ledger_epoch.is_some() {
            return AttentionLedgerCreation::Existed;
        }
        let identity = uuid::Uuid::new_v4().simple().to_string();
        let (enrolled, witness_refusal) = match &guard.attention_continuity_witness {
            Some(witness) => match witness.enroll(&identity) {
                Ok(()) => (true, None),
                Err(detail) => (false, Some(detail)),
            },
            None => (false, None),
        };
        guard.attention_ledger_epoch = Some(1);
        guard.attention_ledger_identity = identity;
        guard.attention_ledger_enrolled = enrolled;
        // The boundary: every item that exists now is older than the
        // ledger.
        guard.attention_older_items = guard.items.keys().cloned().collect();
        if enrolled {
            AttentionLedgerCreation::CreatedEnrolled
        } else {
            AttentionLedgerCreation::CreatedClosed { witness_refusal }
        }
    }

    /// The ledger's head: its identity, its epoch and its two store-wide
    /// counts; `None` while this store has no ledger.
    pub(crate) async fn attention_ledger_head(&self) -> Option<AttentionLedgerHeadFacts> {
        let guard = self.inner.read().await;
        guard
            .attention_ledger_epoch
            .map(|_| MemoryLedgerView { state: &guard }.head())
    }

    /// Give this store the host's continuity witness of its ledger. The
    /// durable store takes one witness once; this store lets a later call
    /// replace it, which only rows use.
    pub(crate) async fn hold_attention_continuity_witness(
        &self,
        witness: Arc<dyn AttentionContinuityWitness>,
    ) {
        self.inner.write().await.attention_continuity_witness = Some(witness);
    }

    /// Whether one attempt may be handed over again: see
    /// `classify_attempt`.
    pub(crate) async fn classify_attention_attempt(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        ask: &AttentionAttemptAsk,
    ) -> Result<AttentionAttemptReading, AttentionLedgerError> {
        // The write lock: the witness's reading may settle an intent.
        let guard = self.inner.write().await;
        let now = Utc::now();
        guard.classify_attention_attempt(realm_id, namespace, binding_id, ask, now)
    }

    /// Tell the ledger that this store was put back from an older copy:
    /// every row written before now is of an older epoch and is trusted by
    /// nothing. The witness this store holds is then seated on the ledger
    /// again: the declared restore is the one act that does. Returns the
    /// new epoch.
    pub(crate) async fn declare_attention_weighing_restored(
        &self,
    ) -> Result<u64, AttentionLedgerError> {
        let mut guard = self.inner.write().await;
        let epoch = guard
            .attention_ledger_epoch
            .ok_or(AttentionLedgerError::NoLedger)?
            + 1;
        guard.attention_ledger_epoch = Some(epoch);
        if guard.attention_continuity_witness.is_some() {
            guard.attention_ledger_enrolled = true;
        }
        // The boundary moves with the restore: an item whose record the
        // copy does not hold is not new, so every item that exists now is
        // behind it.
        let every_item = guard.items.keys().cloned().collect::<Vec<_>>();
        guard.attention_older_items.extend(every_item);
        if let Some(witness) = &guard.attention_continuity_witness {
            // The epoch is raised whether or not the witness can be bound:
            // a witness of an older epoch carries nothing, so nothing
            // starts.
            witness
                .reseat(&MemoryLedgerView { state: &guard }.head())
                .map_err(witness_refused)?;
        }
        Ok(epoch)
    }

    /// The mark: see `mark_in`. `written_by` is who made the write, as the
    /// caller read it from the commit's origin.
    pub(crate) async fn mark_attention_unweighed(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
        written_by: AttentionWriteAttribution,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let mut guard = self.inner.write().await;
        let now = Utc::now();
        guard.mark_attention_unweighed(
            realm_id,
            namespace,
            binding_id,
            expected_binding_revision,
            written_by,
            now,
        )
    }

    pub(crate) async fn decide_attention_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        offer: AttentionTurnStartOffer,
    ) -> Result<AttentionTurnStartDecision, AttentionLedgerError> {
        let mut guard = self.inner.write().await;
        let now = Utc::now();
        guard.decide_attention_turn_start(realm_id, namespace, binding_id, offer, now)
    }

    pub(crate) async fn complete_attention_turn(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
        weighed_through_item_revision: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let mut guard = self.inner.write().await;
        guard.complete_attention_turn(
            realm_id,
            namespace,
            binding_id,
            item_revision,
            offered_starts,
            weighed_through_item_revision,
        )
    }

    /// Withdraw a start whose hand-over was refused: see `withdraw_in`.
    pub(crate) async fn withdraw_attention_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let mut guard = self.inner.write().await;
        guard.withdraw_attention_turn_start(
            realm_id,
            namespace,
            binding_id,
            item_revision,
            offered_starts,
        )
    }

    /// Record that a started turn's run ended without completing: see
    /// `end_turn_in`.
    pub(crate) async fn record_attention_turn_ended(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        end: &AttentionTurnEnd,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let mut guard = self.inner.write().await;
        guard.record_attention_turn_ended(realm_id, namespace, binding_id, end)
    }

    /// Reconcile a binding's record: see `reconcile_in`. The record and the
    /// receipt are written under the store's one lock.
    pub(crate) async fn reconcile_attention_weighing(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        reconciliation: &AttentionReconciliation,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let mut guard = self.inner.write().await;
        let now = Utc::now();
        guard.reconcile_attention_weighing(realm_id, namespace, binding_id, reconciliation, now)
    }

    /// The records of one namespace that await a reconciliation under
    /// `scope`: see the state's method of the same name.
    pub(crate) async fn attention_records_awaiting_reconciliation(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        scope: attention_dsl::AttentionReconciliationScope,
    ) -> Result<Vec<AttentionRecordAwaiting>, AttentionLedgerError> {
        let guard = self.inner.read().await;
        guard.attention_records_awaiting_reconciliation(realm_id, namespace, scope, Utc::now())
    }

    /// The settling reading a host makes once at its start: see the
    /// state's method of the same name.
    pub(crate) async fn settle_attention_continuity(&self) -> Result<bool, AttentionLedgerError> {
        self.inner.write().await.settle_attention_continuity()
    }

    /// The namespaces that hold ledger rows: see the state's method of the
    /// same name.
    pub(crate) async fn attention_ledger_namespaces(
        &self,
    ) -> Result<Vec<AttentionLedgerNamespace>, AttentionLedgerError> {
        self.inner.read().await.attention_ledger_namespaces()
    }

    /// Every reconciliation's receipt, in the order they were made.
    pub(crate) async fn attention_reconciliations(&self) -> Vec<AttentionReconciliationReceipt> {
        self.inner.read().await.attention_reconciliations.clone()
    }

    pub(crate) async fn attention_weighing(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Option<AttentionWeighing> {
        self.attention_ledger_row(realm_id, namespace, binding_id)
            .await
            .map(|row| row.weighing)
    }

    pub(crate) async fn attention_ledger_row(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Option<AttentionLedgerRow> {
        let guard = self.inner.read().await;
        guard
            .attention_weighing
            .get(&attention_key(realm_id, namespace, binding_id))
            .cloned()
    }
}

// --- the durable store's ledger ---

/// The weighing ledger's own schema domain in the WorkGraph file. It is not
/// part of the `workgraph` domain: a binary that does not know it never
/// reads or writes it, and its tables hold no foreign key into, and no
/// trigger on, the WorkGraph tables. Only
/// `SqliteWorkGraphStore::ensure_attention_weighing_ledger` creates it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const ATTENTION_WEIGHING_DOMAIN: meerkat_sqlite::SchemaDomain =
    meerkat_sqlite::SchemaDomain {
        name: "workgraph-attention-weighing",
        migrations: &[
            meerkat_sqlite::Migration {
                version: 1,
                name: "weighing-ledger",
                apply: migration_0001_attention_weighing_ledger,
            },
            meerkat_sqlite::Migration {
                version: 2,
                name: "incomplete-end-acknowledgment-and-mark-writer",
                apply: migration_0002_acknowledgment_and_mark_writer,
            },
        ],
        initialize_current: initialize_current_attention_weighing_ledger,
        allowed_existing_versions: &[1, 2],
        bridge_recoverable_versions: &[],
        released_predecessors: &[meerkat_sqlite::SchemaPredecessor {
            version: 1,
            verify: verify_first_attention_weighing_ledger,
        }],
        owned_objects: &[
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_attention_weighing",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_attention_weighing_item",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_attention_weighing_head",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_attention_weighing_reconciliation",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_attention_weighing_older_items",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_attention_weighing_handover",
            },
        ],
        retired_objects: &[],
    };

/// The ledger's tables: one row per attention binding, keyed by plain
/// columns; the one-row head with the ledger's identity, its epoch, its
/// counts of committed starts and of committed resolutions and whether a
/// witness is enrolled for it; one row per reconciliation; the boundary
/// (the id of every item that exists when the ledger is created: a binding
/// created later on one of those items that has no ledger row begins
/// unresolved); and the hand-over target recorded with each start.
///
/// The tables are not the ledger. The ledger comes into being with its head
/// row, which only `SqliteWorkGraphStore::ensure_attention_weighing_ledger`
/// writes, in one transaction with the boundary and the witness's
/// enrollment. A file that has the tables and no head row has no ledger.
#[cfg(not(target_arch = "wasm32"))]
fn migration_0001_attention_weighing_ledger(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        r"
        CREATE TABLE IF NOT EXISTS workgraph_attention_weighing (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            binding_id TEXT NOT NULL,
            item_id TEXT NOT NULL,
            target_key TEXT NOT NULL,
            epoch INTEGER NOT NULL,
            row_revision INTEGER NOT NULL,
            weighing_json TEXT NOT NULL,
            updated_at_utc TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, binding_id)
        );
        CREATE INDEX IF NOT EXISTS idx_workgraph_attention_weighing_item
            ON workgraph_attention_weighing (realm_id, namespace, item_id);
        CREATE TABLE IF NOT EXISTS workgraph_attention_weighing_head (
            id INTEGER NOT NULL PRIMARY KEY,
            epoch INTEGER NOT NULL,
            store_identity TEXT NOT NULL,
            committed_starts INTEGER NOT NULL,
            committed_resolutions INTEGER NOT NULL,
            enrolled INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS workgraph_attention_weighing_older_items (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            item_id TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, item_id)
        );
        CREATE TABLE IF NOT EXISTS workgraph_attention_weighing_reconciliation (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            binding_id TEXT NOT NULL,
            row_revision INTEGER NOT NULL,
            item_id TEXT NOT NULL,
            item_revision INTEGER NOT NULL,
            starts INTEGER NOT NULL,
            reconciled_from TEXT NOT NULL,
            principal TEXT NOT NULL,
            reason TEXT NOT NULL,
            at_utc TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, binding_id, row_revision)
        );
        CREATE TABLE IF NOT EXISTS workgraph_attention_weighing_handover (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            binding_id TEXT NOT NULL,
            starts INTEGER NOT NULL,
            handover_target TEXT NOT NULL,
            at_utc TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, binding_id, starts)
        );
        ",
    )
}

/// Version 2 of the ledger: a reconciliation's receipt says which
/// incomplete end it acknowledged and which marked write that act kept owed
/// (0 for both on every receipt written before), and
/// a row names the writer of the write its marked revision stands for. A
/// binary that knows only version 1 answers a version 2 ledger as a
/// version it does not know and neither reads nor writes it.
#[cfg(not(target_arch = "wasm32"))]
fn migration_0002_acknowledgment_and_mark_writer(
    tx: &Transaction<'_>,
) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        r"
        ALTER TABLE workgraph_attention_weighing_reconciliation
            ADD COLUMN acknowledged_incomplete_end_starts INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE workgraph_attention_weighing_reconciliation
            ADD COLUMN kept_marked_item_revision INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE workgraph_attention_weighing
            ADD COLUMN marked_by_json TEXT;
        ",
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn initialize_current_attention_weighing_ledger(
    tx: &Transaction<'_>,
) -> Result<(), rusqlite::Error> {
    migration_0001_attention_weighing_ledger(tx)?;
    migration_0002_acknowledgment_and_mark_writer(tx)
}

/// The objects of the ledger's version 1: the same six as now.
#[cfg(not(target_arch = "wasm32"))]
const FIRST_ATTENTION_WEIGHING_LEDGER_OBJECTS: &[meerkat_sqlite::SchemaObject] =
    ATTENTION_WEIGHING_DOMAIN.owned_objects;

#[cfg(not(target_arch = "wasm32"))]
fn verify_first_attention_weighing_ledger(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &ATTENTION_WEIGHING_DOMAIN,
        FIRST_ATTENTION_WEIGHING_LEDGER_OBJECTS,
        migration_0001_attention_weighing_ledger,
    )
}

/// Bring the ledger into being: the head row, the boundary and the
/// witness's enrollment, in the caller's one transaction. The identity is
/// minted here and the witness is enrolled for it BEFORE the commit, so no
/// committed state holds a ledger that could be enrolled later by anything
/// but a declared restore. A file that already holds ledger rows is not a
/// first creation: its head was lost, and the new head is closed and of an
/// epoch above every row's.
#[cfg(not(target_arch = "wasm32"))]
fn create_ledger_in_transaction(
    tx: &Transaction<'_>,
    witness: Option<&dyn AttentionContinuityWitness>,
) -> Result<AttentionLedgerCreation, WorkGraphError> {
    let exists: bool = tx
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM workgraph_attention_weighing_head WHERE id = 1)",
            [],
            |row| row.get(0),
        )
        .map_err(ledger_store_error)?;
    if exists {
        return Ok(AttentionLedgerCreation::Existed);
    }
    let newest_row_epoch: Option<i64> = tx
        .query_row(
            "SELECT MAX(epoch) FROM workgraph_attention_weighing",
            [],
            |row| row.get(0),
        )
        .map_err(ledger_store_error)?;
    let identity = uuid::Uuid::new_v4().simple().to_string();
    let (epoch, enrolled, witness_refusal) = match (newest_row_epoch, witness) {
        (Some(row_epoch), _) => (
            row_epoch + 1,
            false,
            Some("the file holds rows of an earlier ledger".to_string()),
        ),
        (None, Some(witness)) => match witness.enroll(&identity) {
            Ok(()) => (1, true, None),
            Err(detail) => (1, false, Some(detail)),
        },
        (None, None) => (1, false, None),
    };
    tx.execute(
        "INSERT INTO workgraph_attention_weighing_head
            (id, epoch, store_identity, committed_starts, committed_resolutions, enrolled)
         VALUES (1, ?1, ?2, 0, 0, ?3)",
        params![epoch, identity, enrolled],
    )
    .map_err(ledger_store_error)?;
    // The boundary: every item that exists now is older than the ledger.
    tx.execute(
        "INSERT OR IGNORE INTO workgraph_attention_weighing_older_items
            (realm_id, namespace, item_id)
         SELECT realm_id, namespace, item_id FROM workgraph_items",
        [],
    )
    .map_err(ledger_store_error)?;
    Ok(if enrolled {
        AttentionLedgerCreation::CreatedEnrolled
    } else {
        AttentionLedgerCreation::CreatedClosed { witness_refusal }
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn ledger_store_error(error: impl std::fmt::Display) -> WorkGraphError {
    WorkGraphError::Store(error.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn ledger_number(value: u64) -> Result<i64, WorkGraphError> {
    i64::try_from(value).map_err(ledger_store_error)
}

/// What a file says of its weighing ledger.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum LedgerHead {
    /// The file has no weighing ledger: no ledger domain, or its tables
    /// with no head row yet.
    Absent,
    /// The ledger of the version this binary knows, and its epoch.
    Current { epoch: u64 },
    /// A ledger of a later version, which this binary does not know. This
    /// binary neither reads nor writes it.
    UnknownVersion { version: i64 },
    /// A ledger of an earlier version: the creation calls migrate it, and
    /// until one has, this binary neither reads nor writes it.
    Earlier { version: i64 },
    /// The ledger is there and its head cannot be read.
    Unreadable { detail: String },
}

/// Read the ledger's head. It answers for every file: a head that cannot be
/// read is an answer of its own, never an error of the caller's act.
#[cfg(not(target_arch = "wasm32"))]
fn ledger_head(conn: &Connection) -> LedgerHead {
    let version = match meerkat_sqlite::domain_version(conn, ATTENTION_WEIGHING_DOMAIN.name) {
        Ok(version) => version,
        Err(error) => {
            return LedgerHead::Unreadable {
                detail: error.to_string(),
            };
        }
    };
    match version {
        None => LedgerHead::Absent,
        Some(version) if version > ATTENTION_WEIGHING_DOMAIN.supported_version() => {
            LedgerHead::UnknownVersion { version }
        }
        Some(version) if version < ATTENTION_WEIGHING_DOMAIN.supported_version() => {
            LedgerHead::Earlier { version }
        }
        Some(_) => {
            let epoch = conn
                .query_row(
                    "SELECT epoch FROM workgraph_attention_weighing_head WHERE id = 1",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map_err(|error| error.to_string())
                .and_then(|epoch| {
                    epoch
                        .map(|epoch| u64::try_from(epoch).map_err(|error| error.to_string()))
                        .transpose()
                });
            match epoch {
                Ok(Some(epoch)) => LedgerHead::Current { epoch },
                Ok(None) => LedgerHead::Absent,
                Err(detail) => LedgerHead::Unreadable { detail },
            }
        }
    }
}

/// The ledger's epoch, or `None` when this file has no ledger of the
/// version this binary knows.
#[cfg(not(target_arch = "wasm32"))]
fn ledger_epoch(conn: &Connection) -> Result<Option<u64>, WorkGraphError> {
    match ledger_head(conn) {
        LedgerHead::Absent | LedgerHead::UnknownVersion { .. } | LedgerHead::Earlier { .. } => {
            Ok(None)
        }
        LedgerHead::Current { epoch } => Ok(Some(epoch)),
        LedgerHead::Unreadable { detail } => Err(ledger_store_error(format!(
            "the weighing ledger's head cannot be read: {detail}"
        ))),
    }
}

/// The ledger's epoch for a weighing call, or the typed refusal that says
/// why there is none: no ledger, a ledger of an unknown version, or a head
/// that cannot be read.
#[cfg(not(target_arch = "wasm32"))]
fn require_ledger_epoch(conn: &Connection) -> Result<u64, AttentionLedgerError> {
    match ledger_head(conn) {
        LedgerHead::Absent => Err(AttentionLedgerError::NoLedger),
        LedgerHead::UnknownVersion { version } => {
            Err(AttentionLedgerError::UnknownLedgerVersion { version })
        }
        LedgerHead::Earlier { version } => {
            Err(AttentionLedgerError::EarlierLedgerVersion { version })
        }
        LedgerHead::Current { epoch } => Ok(epoch),
        LedgerHead::Unreadable { detail } => Err(ledger_store_error(format!(
            "the weighing ledger's head cannot be read: {detail}"
        ))
        .into()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
type RawLedgerRow = (String, String, i64, i64, String, Option<String>);

#[cfg(not(target_arch = "wasm32"))]
fn parse_ledger_row(binding_id: &str, raw: RawLedgerRow) -> Result<AttentionLedgerRow, String> {
    let (item_id, target_key, epoch, row_revision, weighing_json, marked_by_json) = raw;
    let weighing: AttentionWeighing = serde_json::from_str(&weighing_json)
        .map_err(|err| format!("row of binding {binding_id}: {err}"))?;
    let marked_by: Option<AttentionWriter> = marked_by_json
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(|err| format!("row of binding {binding_id}: the mark's writer: {err}"))?;
    Ok(AttentionLedgerRow {
        weighing,
        marked_by,
        item_id,
        target_key,
        epoch: u64::try_from(epoch).map_err(|err| format!("row of binding {binding_id}: {err}"))?,
        row_revision: u64::try_from(row_revision)
            .map_err(|err| format!("row of binding {binding_id}: {err}"))?,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn select_ledger_row(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    binding_id: &str,
) -> Result<Option<AttentionLedgerRow>, AttentionLedgerError> {
    let raw: Option<RawLedgerRow> = conn
        .query_row(
            "SELECT item_id, target_key, epoch, row_revision, weighing_json, marked_by_json
             FROM workgraph_attention_weighing
             WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3",
            params![realm_id, namespace.as_str(), binding_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(ledger_store_error)?;
    match raw {
        None => Ok(None),
        Some(raw) => parse_ledger_row(binding_id, raw)
            .map(Some)
            .map_err(|detail| AttentionLedgerError::UnreadableRow {
                binding_id: binding_id.to_string(),
                detail,
            }),
    }
}

/// Whether the durable store's prune must leave a terminal binding: see
/// `row_keeps_its_binding`. A file with no ledger keeps none; a ledger this
/// binary cannot read, and a row it cannot read, keep the binding.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn prune_must_leave(
    conn: &Connection,
    realm_id: &str,
    namespace: &str,
    binding_id: &str,
) -> bool {
    let ledger_epoch = match ledger_head(conn) {
        LedgerHead::Absent => return false,
        LedgerHead::UnknownVersion { .. }
        | LedgerHead::Earlier { .. }
        | LedgerHead::Unreadable { .. } => return true,
        LedgerHead::Current { epoch } => epoch,
    };
    let raw = conn
        .query_row(
            "SELECT item_id, target_key, epoch, row_revision, weighing_json, marked_by_json
             FROM workgraph_attention_weighing
             WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3",
            params![realm_id, namespace, binding_id],
            |row| -> Result<RawLedgerRow, rusqlite::Error> {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional();
    match raw {
        Ok(None) => false,
        Ok(Some(raw)) => match parse_ledger_row(binding_id, raw) {
            Ok(row) => row_keeps_its_binding(&row, ledger_epoch),
            Err(_) => true,
        },
        Err(_) => true,
    }
}

/// Every ledger row of an item, by binding id, through the ledger's own
/// index. A row that cannot be read is `None`.
#[cfg(not(target_arch = "wasm32"))]
fn list_ledger_rows_of_item(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_id: &str,
) -> Result<Vec<(String, Option<AttentionLedgerRow>)>, WorkGraphError> {
    let mut statement = conn
        .prepare(
            "SELECT binding_id, item_id, target_key, epoch, row_revision, weighing_json,
                    marked_by_json
             FROM workgraph_attention_weighing
             WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3
             ORDER BY binding_id ASC",
        )
        .map_err(ledger_store_error)?;
    let rows = statement
        .query_map(params![realm_id, namespace.as_str(), item_id], |row| {
            let binding_id: String = row.get(0)?;
            let raw: RawLedgerRow = (
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            );
            Ok((binding_id, raw))
        })
        .map_err(ledger_store_error)?;
    let mut listed = Vec::new();
    for row in rows {
        let (binding_id, raw) = row.map_err(ledger_store_error)?;
        let parsed = parse_ledger_row(&binding_id, raw).ok();
        listed.push((binding_id, parsed));
    }
    Ok(listed)
}

/// The other bindings of an item as far as they can be read, whatever their
/// phase, and the ids of those that cannot.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
struct OtherBindings {
    readable: Vec<WorkAttentionBinding>,
    /// A stored binding of the item, or one whose item cannot be told, that
    /// does not decode. Each counts as a row that cannot be read.
    unreadable: Vec<String>,
}

/// The item id inside a stored binding that does not decode as a binding
/// but is still JSON.
#[cfg(not(target_arch = "wasm32"))]
fn stored_item_id(attention_json: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(attention_json)
        .ok()?
        .get("work_ref")?
        .get("item_id")?
        .as_str()
        .map(str::to_string)
}

/// Read an item's other bindings without decoding the bindings of other
/// items that the ledger knows. Two reads: the bindings the item's ledger
/// rows name, one by key each; and the bindings of the realm and namespace
/// that have no ledger row at all, which are the ones older than the
/// ledger. The second read is a scan of that realm and namespace's binding
/// keys inside the creating transaction, with one probe of the ledger each;
/// it decodes only bindings with no row, and is empty once every binding
/// has one. A stored binding that does not decode never fails the read: one
/// of this item counts as unreadable; one of another item is skipped; one
/// that is not JSON at all has an unknown item and counts as unreadable.
#[cfg(not(target_arch = "wasm32"))]
fn other_bindings_of_item(
    conn: &Connection,
    item: &WorkItem,
    attention: &WorkAttentionBinding,
    rows: &[(String, Option<AttentionLedgerRow>)],
) -> Result<OtherBindings, WorkGraphError> {
    let mut found = OtherBindings::default();
    for (binding_id, _) in rows {
        if binding_id.as_str() == attention.binding_id.as_str() {
            continue;
        }
        let stored = conn
            .query_row(
                "SELECT attention_json FROM workgraph_attention
                 WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3",
                params![item.realm_id, item.namespace.as_str(), binding_id],
                |row| Ok(row.get_ref(0)?.as_str().ok().map(str::to_string)),
            )
            .optional()
            .map_err(ledger_store_error)?;
        match stored {
            // The binding was removed; its row is read by itself.
            None => {}
            Some(stored) => {
                match stored
                    .as_deref()
                    .map(serde_json::from_str::<WorkAttentionBinding>)
                {
                    Some(Ok(binding)) => found.readable.push(binding),
                    _ => found.unreadable.push(binding_id.clone()),
                }
            }
        }
    }
    let mut statement = conn
        .prepare(
            "SELECT a.binding_id, a.attention_json
               FROM workgraph_attention a
              WHERE a.realm_id = ?1 AND a.namespace = ?2 AND a.binding_id != ?3
                AND NOT EXISTS (
                    SELECT 1 FROM workgraph_attention_weighing w
                     WHERE w.realm_id = a.realm_id AND w.namespace = a.namespace
                       AND w.binding_id = a.binding_id)
              ORDER BY a.binding_id ASC",
        )
        .map_err(ledger_store_error)?;
    let stored = statement
        .query_map(
            params![
                item.realm_id,
                item.namespace.as_str(),
                attention.binding_id.as_str()
            ],
            |row| {
                let binding_id: String = row.get(0)?;
                let attention_json = row.get_ref(1)?.as_str().ok().map(str::to_string);
                Ok((binding_id, attention_json))
            },
        )
        .map_err(ledger_store_error)?;
    for stored in stored {
        let (binding_id, attention_json) = stored.map_err(ledger_store_error)?;
        let Some(attention_json) = attention_json else {
            found.unreadable.push(binding_id);
            continue;
        };
        match serde_json::from_str::<WorkAttentionBinding>(&attention_json) {
            Ok(binding) => {
                if binding.work_ref.item_id == item.id {
                    found.readable.push(binding);
                }
            }
            Err(_) => match stored_item_id(&attention_json) {
                Some(other) if other != item.id.as_str() => {}
                _ => found.unreadable.push(binding_id),
            },
        }
    }
    Ok(found)
}

/// Write a ledger row: inserted when the binding has none, otherwise
/// replaced only if its revision is still the one that was read.
#[cfg(not(target_arch = "wasm32"))]
fn write_ledger_row(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    binding_id: &str,
    row: &AttentionLedgerRow,
    previous_revision: Option<u64>,
    now: DateTime<Utc>,
) -> Result<(), AttentionLedgerError> {
    let weighing_json = serde_json::to_string(&row.weighing).map_err(ledger_store_error)?;
    let marked_by_json = row
        .marked_by
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(ledger_store_error)?;
    let epoch = ledger_number(row.epoch)?;
    let row_revision = ledger_number(row.row_revision)?;
    let changed = match previous_revision {
        None => conn.execute(
            "INSERT INTO workgraph_attention_weighing
                (realm_id, namespace, binding_id, item_id, target_key, epoch, row_revision,
                 weighing_json, updated_at_utc, marked_by_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                realm_id,
                namespace.as_str(),
                binding_id,
                row.item_id,
                row.target_key,
                epoch,
                row_revision,
                weighing_json,
                now.to_rfc3339(),
                marked_by_json,
            ],
        ),
        Some(previous_revision) => conn.execute(
            "UPDATE workgraph_attention_weighing
                SET epoch = ?4, row_revision = ?5, weighing_json = ?6, updated_at_utc = ?7,
                    marked_by_json = ?9
              WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3 AND row_revision = ?8",
            params![
                realm_id,
                namespace.as_str(),
                binding_id,
                epoch,
                row_revision,
                weighing_json,
                now.to_rfc3339(),
                ledger_number(previous_revision)?,
                marked_by_json,
            ],
        ),
    }
    .map_err(ledger_store_error)?;
    if changed != 1 {
        return Err(AttentionLedgerError::StaleRow {
            binding_id: binding_id.to_string(),
        });
    }
    Ok(())
}

/// Write the first ledger row of a binding inside the transaction that
/// creates it. With no ledger in the file, or a ledger of a version this
/// binary does not know, it writes nothing. `item` is the binding's item
/// when the creating transaction has already read it.
///
/// It never fails the creating act: creating, binding and reassigning are
/// released acts, and the ledger refuses none of them. When the ledger's
/// head, the item or the ledger's rows cannot be read, or the row cannot be
/// written, it writes no row and says so in the log. The binding then has
/// no record, which starts nothing, and a later binding of its item begins
/// unresolved.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn initialize_in_creating_transaction(
    conn: &Connection,
    attention: &WorkAttentionBinding,
    item: Option<&WorkItem>,
    recreated: bool,
    creator: AttentionBindingCreator,
    replaces: Option<&WorkAttentionBindingId>,
) {
    let ledger_epoch = match ledger_head(conn) {
        LedgerHead::Absent | LedgerHead::UnknownVersion { .. } | LedgerHead::Earlier { .. } => {
            return;
        }
        LedgerHead::Current { epoch } => epoch,
        LedgerHead::Unreadable { detail } => {
            tracing::warn!(
                binding_id = %attention.binding_id,
                %detail,
                "the weighing ledger's head cannot be read; the new attention binding gets no weighing record"
            );
            return;
        }
    };
    // A re-created item is behind the boundary whatever becomes of its
    // first row: a later binding of it that finds no row begins unresolved.
    if recreated
        && let Err(error) = conn.execute(
            "INSERT OR IGNORE INTO workgraph_attention_weighing_older_items
                (realm_id, namespace, item_id)
             VALUES (?1, ?2, ?3)",
            params![
                attention.work_ref.realm_id,
                attention.work_ref.namespace.as_str(),
                attention.work_ref.item_id.as_str(),
            ],
        )
    {
        tracing::warn!(
            binding_id = %attention.binding_id,
            %error,
            "the re-created item was not recorded behind the ledger's boundary"
        );
    }
    if let Err(error) = write_first_row(
        conn,
        attention,
        item,
        ledger_epoch,
        recreated,
        creator,
        replaces,
    ) {
        tracing::warn!(
            binding_id = %attention.binding_id,
            %error,
            "the first weighing record of a new attention binding was not written; the binding has no weighing record"
        );
    }
}

/// What an item write does to the weighing ledger, inside the transaction
/// that moves the item: the write, the move of its writer's own records
/// and the marks it makes commit together or not at all, so a write that
/// was answered is on record even when the process is killed right after
/// the answer. The store's item-moving transactions call it after their
/// last write and before their commit; `item` is the item as the write
/// left it and `previous_item_revision` the revision the transaction read
/// the item at before it wrote. It opens no transaction and commits
/// nothing.
///
/// It reads and writes a ledger only when all of these hold, and answers
/// `Ok` with nothing done otherwise:
/// the write carries a mark (the plain item-moving methods carry none);
/// this store handle holds the host's continuity witness (the store's
/// step of a host's start, `attention_ledger_host_start`, does nothing
/// for a host that did not opt in, so such a host's handle holds none);
/// and the file has a ledger of the version this binary knows. It creates
/// and migrates nothing. A ledger with no witness enrolled, and one the
/// witness does not carry, are written like any other: neither a mark nor
/// the move asks continuity. No witness is read and no member of the
/// ledger's head is touched.
///
/// THE WRITER'S OWN RECORDS MOVE WITH ITS WRITE. For every record of the
/// item whose binding's target is the named writer, whatever that
/// binding's mode (`record_is_the_writers_own`), the store itself tells
/// the machine each revision this transaction made, in order
/// (`moved_row_for_own_write`): the record then stands at the written
/// revision, with no mark and no start, and a turn start offered for that
/// binding owes nothing for the write. A claim or a readiness observation
/// that refreshes the item first makes two revisions in one call, and the
/// record is moved over both. Nobody tells this after the commit: a host
/// never infers it, and the ledger has no entry that takes such a telling.
/// The machine moves only a record that
/// stands at exactly the revision the transaction read, with nothing
/// marked: a record that already owed a turn is left as stored and still
/// owes it, and so is a record whose turn runs. A writer's own record is
/// never marked by its own write.
///
/// EVERY NAMED WRITER IS ANOTHER FOR EVERY RECORD BUT ITS OWN. A record of
/// another binding is never moved by this write: it is offered the mark of
/// another's write, as `mark_attention_unweighed_at` makes one for one
/// binding, with the same compare-and-set, and a turn is owed for it. That
/// holds whoever the writer is: a member that pursues the item, a holder
/// of a binding of another mode, a member with no binding of the item, or
/// the host's operator. Nothing here asks who pursues the item, and no
/// stored binding is read but those the item's own records name. What the
/// store cannot prove stays owed. A mark records that another wrote: it
/// gives no binding a right to act and proves nothing about who is
/// entitled when a turn is later asked for. A binding with no row gets
/// none here, and is not read.
///
/// Three answers, kept apart:
///
/// - `Ok`: every record of the item was moved, took the mark, or was left
///   on purpose by the machine (a row of another epoch, a row that does
///   not name its binding, a binding that is not active, an unresolved
///   record, nobody named on a started record, a record of the writer's
///   own that already owed a turn). The write goes on to its commit.
/// - `MarkNotMade`: what the write owes the ledger could not be told or
///   could not be recorded: the ledger's head does not read (every write
///   that carries a mark is then answered so until it reads again); a
///   record of the item does not read, the writer's own included, unless
///   its binding ended; or a stored binding that has a record of this item
///   does not decode, does not recover into the machine, or has a target
///   whose key cannot be read. Nothing that is missing or does not read is
///   taken as permission: the caller lets the transaction go, and neither
///   the write, nor a move, nor a mark is committed. Only the writes on
///   that one item are refused so.
/// - `Write` with the store's error: reading or writing the ledger's rows
///   or the bindings failed in the storage engine. The caller lets the
///   transaction go.
///
/// A record whose binding was removed is moved and marked by nothing: a
/// binding is removed only after it ended, and an ended binding takes
/// neither. A writer whose own binding has no record has nothing to move,
/// and no record is made for it here. A stored binding with no record is
/// never read here, whatever it holds: it refuses no write, and since it
/// has no record nothing is ever started for it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn mark_in_item_write_transaction(
    conn: &Connection,
    handle_holds_witness: bool,
    item: &WorkItem,
    previous_item_revision: u64,
    written_by: &AttentionItemWriteMark,
) -> Result<(), AttentionMarkedWriteError> {
    let writers_sessions = written_by.writers_sessions.as_slice();
    let Some((written_by, now)) = &written_by.mark else {
        return Ok(());
    };
    if !handle_holds_witness {
        return Ok(());
    }
    let ledger_epoch = match ledger_head(conn) {
        LedgerHead::Absent | LedgerHead::UnknownVersion { .. } | LedgerHead::Earlier { .. } => {
            return Ok(());
        }
        LedgerHead::Current { epoch } => epoch,
        LedgerHead::Unreadable { detail } => {
            return Err(AttentionMarkedWriteError::mark_not_made(
                None,
                format!("the weighing ledger's head cannot be read: {detail}"),
            ));
        }
    };
    let rows = list_ledger_rows_of_item(conn, &item.realm_id, &item.namespace, item.id.as_str())?;
    for (binding_id, row) in rows {
        // A binding that was removed leaves its row to be moved and marked
        // by nothing.
        let Some(binding) = stored_binding_of_record(conn, item, &binding_id)? else {
            continue;
        };
        if record_is_the_writers_own(&binding, written_by, writers_sessions)? {
            move_own_record_in_item_write_transaction(
                conn,
                item,
                previous_item_revision,
                row.as_ref(),
                &binding,
                ledger_epoch,
                *now,
            )?;
        } else {
            mark_binding_in_item_write_transaction(
                conn,
                item,
                row.as_ref(),
                &binding,
                ledger_epoch,
                written_by,
                *now,
            )?;
        }
    }
    Ok(())
}

/// What a binding of the item says of the writer, from the reading of
/// its target: it is the writer's own, or it is not, or it cannot be
/// told, which is a mark that cannot be made. Taking a target whose key
/// cannot be read as the writer's would move a record on a guess; taking
/// it as another's could mark a writer's own write.
fn whose_binding(
    target_is_the_writer: Option<bool>,
    binding_id: &str,
) -> Result<bool, AttentionMarkedWriteError> {
    target_is_the_writer.ok_or_else(|| {
        AttentionMarkedWriteError::mark_not_made(
            Some(binding_id),
            "the binding's target key cannot be read, so whether the binding is the writer's cannot be told",
        )
    })
}

/// Whether a record is the writer's own: its binding's target is the
/// named writer, whatever the binding's mode or status and whatever the
/// record says. A marked write moves such a record with the write
/// (`moved_row_for_own_write`) and never marks it: the writer does not owe
/// itself a weighing of its own write. It is the comparison the store
/// already makes for every mark, so no fact of the machine is repeated. A
/// write that names nobody has no writer: no record is its own.
///
/// A binding can name a member's session while the member writes under
/// its own key. The two keys never compare equal, so the binding is the
/// writer's own also when its target is one of `writers_sessions`: the
/// sessions the host said, with the write's mark, are the named writer's.
/// Where the host said it of no session, such a binding is another's for
/// this write and its record owes a turn.
fn record_is_the_writers_own(
    binding: &WorkAttentionBinding,
    written_by: &AttentionWriteAttribution,
    writers_sessions: &[WorkOwnerKey],
) -> Result<bool, AttentionMarkedWriteError> {
    let Some(writer) = written_by.writer() else {
        return Ok(false);
    };
    let target = binding.target.owner_key();
    if let Ok(target) = &target
        && writers_sessions.contains(target)
    {
        return Ok(true);
    }
    whose_binding(
        target_is_the_writer(target, writer),
        binding.binding_id.as_str(),
    )
}

/// The stored binding a ledger row of `item` names, or `None` when it was
/// removed. A binding that does not decode is a mark that cannot be made.
#[cfg(not(target_arch = "wasm32"))]
fn stored_binding_of_record(
    conn: &Connection,
    item: &WorkItem,
    binding_id: &str,
) -> Result<Option<WorkAttentionBinding>, AttentionMarkedWriteError> {
    let stored = conn
        .query_row(
            "SELECT attention_json FROM workgraph_attention
             WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3",
            params![item.realm_id, item.namespace.as_str(), binding_id],
            |found| Ok(found.get_ref(0)?.as_str().ok().map(str::to_string)),
        )
        .optional()
        .map_err(ledger_store_error)?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    stored
        .as_deref()
        .ok_or_else(|| "the stored binding is not text".to_string())
        .and_then(|json| {
            serde_json::from_str::<WorkAttentionBinding>(json).map_err(|error| error.to_string())
        })
        .map(Some)
        .map_err(|detail| {
            AttentionMarkedWriteError::mark_not_made(
                Some(binding_id),
                format!("the stored binding does not decode: {detail}"),
            )
        })
}

/// The move of the writer's own record for one binding whose target is
/// the writer: `moved_row_for_own_write`, written with the row's
/// compare-and-set. `row` is `None` for a record that does not read: that
/// is a mark that cannot be made unless the binding ended, since what such
/// a record holds cannot be said and nothing may be taken as weighed on
/// its strength.
#[cfg(not(target_arch = "wasm32"))]
fn move_own_record_in_item_write_transaction(
    conn: &Connection,
    item: &WorkItem,
    previous_item_revision: u64,
    row: Option<&AttentionLedgerRow>,
    binding: &WorkAttentionBinding,
    ledger_epoch: u64,
    now: DateTime<Utc>,
) -> Result<(), AttentionMarkedWriteError> {
    let binding_id = binding.binding_id.as_str();
    let Some(row) = row else {
        if binding.status.is_terminal() {
            return Ok(());
        }
        return Err(AttentionMarkedWriteError::mark_not_made(
            Some(binding_id),
            "the writer's own weighing record cannot be read",
        ));
    };
    if let Some(next) = moved_row_for_own_write(
        binding,
        item,
        previous_item_revision,
        row,
        ledger_epoch,
        now,
    )? {
        write_ledger_row(
            conn,
            &item.realm_id,
            &item.namespace,
            binding_id,
            &next,
            Some(row.row_revision),
            now,
        )
        .map_err(|error| match error {
            AttentionLedgerError::Store(error) => AttentionMarkedWriteError::Write(*error),
            other => {
                AttentionMarkedWriteError::mark_not_made(Some(binding_id), format!("{other:?}"))
            }
        })?;
    }
    Ok(())
}

/// One binding's part of `mark_in_item_write_transaction`. `row` is `None`
/// for a record that does not read.
#[cfg(not(target_arch = "wasm32"))]
fn mark_binding_in_item_write_transaction(
    conn: &Connection,
    item: &WorkItem,
    row: Option<&AttentionLedgerRow>,
    binding: &WorkAttentionBinding,
    ledger_epoch: u64,
    written_by: &AttentionWriteAttribution,
    now: DateTime<Utc>,
) -> Result<(), AttentionMarkedWriteError> {
    let binding_id = binding.binding_id.as_str();
    let Some(row) = row else {
        // A binding that stopped or was superseded takes no mark whatever
        // its record says, so a record of it that does not read owes none.
        // Any other record that does not read is a mark that cannot be
        // made, the writer's own included: what such a record holds cannot
        // be said, so it is not decided here that nothing is owed to it.
        if binding.status.is_terminal() {
            return Ok(());
        }
        return Err(AttentionMarkedWriteError::mark_not_made(
            Some(binding_id),
            "the binding's weighing record cannot be read",
        ));
    };
    // The caller hands over only records that are not the writer's own:
    // the writer's own record is moved by its write and never marked.
    if let Some(next) = mark_row_for_item_write(binding, item, row, ledger_epoch, written_by, now)?
    {
        write_ledger_row(
            conn,
            &item.realm_id,
            &item.namespace,
            binding_id,
            &next,
            Some(row.row_revision),
            now,
        )
        .map_err(|error| match error {
            AttentionLedgerError::Store(error) => AttentionMarkedWriteError::Write(*error),
            other => {
                AttentionMarkedWriteError::mark_not_made(Some(binding_id), format!("{other:?}"))
            }
        })?;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn write_first_row(
    conn: &Connection,
    attention: &WorkAttentionBinding,
    item: Option<&WorkItem>,
    ledger_epoch: u64,
    recreated: bool,
    creator: AttentionBindingCreator,
    replaces: Option<&WorkAttentionBindingId>,
) -> Result<(), WorkGraphError> {
    let work_ref = &attention.work_ref;
    let read;
    let item = match item {
        Some(item) => item,
        None => {
            read = select_item(
                conn,
                &work_ref.realm_id,
                &work_ref.namespace,
                &work_ref.item_id,
            )?
            .ok_or_else(|| WorkGraphError::NotFound {
                realm_id: work_ref.realm_id.clone(),
                namespace: work_ref.namespace.clone(),
                id: work_ref.item_id.clone(),
            })?;
            &read
        }
    };
    let mut rows =
        list_ledger_rows_of_item(conn, &item.realm_id, &item.namespace, item.id.as_str())?;
    let bindings = other_bindings_of_item(conn, item, attention, &rows)?;
    // A stored binding that cannot be read is closed like a row that cannot
    // be read: the new binding begins unresolved.
    rows.extend(
        bindings
            .unreadable
            .into_iter()
            .map(|binding_id| (binding_id, None)),
    );
    let item_older_than_ledger = conn
        .query_row(
            "SELECT 1 FROM workgraph_attention_weighing_older_items
              WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3",
            params![item.realm_id, item.namespace.as_str(), item.id.as_str()],
            |_| Ok(()),
        )
        .optional()
        .map_err(ledger_store_error)?
        .is_some();
    let creation = BindingCreation {
        recreated,
        item_older_than_ledger,
    };
    let origin = origin_for_new_binding(item, ledger_epoch, &rows, &bindings.readable, creation);
    let replaced = replaced_record_among(&rows, replaces);
    let first = mint_first_record_created_by(attention, item.revision, origin, creator, replaced)?;
    let row = first_ledger_row(attention, first, ledger_epoch)?;
    write_ledger_row(
        conn,
        &work_ref.realm_id,
        &work_ref.namespace,
        attention.binding_id.as_str(),
        &row,
        None,
        Utc::now(),
    )
    .map_err(|error| match error {
        AttentionLedgerError::Store(error) => *error,
        other => WorkGraphError::Store(format!(
            "the first weighing record of attention binding {} was not written: {other:?}",
            attention.binding_id
        )),
    })
}

/// Write a reconciliation's receipt beside the row it reconciled, keyed by
/// the row's revision after that write.
#[cfg(not(target_arch = "wasm32"))]
fn write_reconciliation_receipt(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    receipt: &AttentionReconciliationReceipt,
) -> Result<(), AttentionLedgerError> {
    let row =
        select_ledger_row(conn, realm_id, namespace, &receipt.binding_id)?.ok_or_else(|| {
            WorkGraphError::Store(format!(
                "the reconciled weighing record of attention binding {} has no row",
                receipt.binding_id
            ))
        })?;
    let reconciled_from = record_name(receipt.reconciled_from)?;
    conn.execute(
        "INSERT INTO workgraph_attention_weighing_reconciliation
            (realm_id, namespace, binding_id, row_revision, item_id, item_revision, starts,
             reconciled_from, acknowledged_incomplete_end_starts, kept_marked_item_revision,
             principal, reason, at_utc)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            realm_id,
            namespace.as_str(),
            receipt.binding_id,
            ledger_number(row.row_revision)?,
            receipt.item_id,
            ledger_number(receipt.item_revision)?,
            ledger_number(receipt.starts)?,
            reconciled_from,
            ledger_number(receipt.acknowledged_incomplete_end_starts)?,
            ledger_number(receipt.kept_marked_item_revision)?,
            receipt.principal,
            receipt.reason,
            receipt.at.to_rfc3339(),
        ],
    )
    .map_err(ledger_store_error)?;
    Ok(())
}

/// A record value as the ledger's own tables spell it.
#[cfg(not(target_arch = "wasm32"))]
fn record_name(record: attention_dsl::AttentionWeighingRecord) -> Result<String, WorkGraphError> {
    serde_json::to_value(record)
        .map_err(ledger_store_error)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| ledger_store_error("a weighing record value is not a string"))
}

#[cfg(not(target_arch = "wasm32"))]
fn record_from_name(name: &str) -> Result<attention_dsl::AttentionWeighingRecord, WorkGraphError> {
    serde_json::from_value(serde_json::Value::String(name.to_string())).map_err(ledger_store_error)
}

/// The ledger's head as its row stores it.
#[cfg(not(target_arch = "wasm32"))]
fn ledger_head_facts(conn: &Connection) -> Result<AttentionLedgerHeadFacts, AttentionLedgerError> {
    let epoch = require_ledger_epoch(conn)?;
    let (store_identity, committed_starts, committed_resolutions, enrolled) = conn
        .query_row(
            "SELECT store_identity, committed_starts, committed_resolutions, enrolled
               FROM workgraph_attention_weighing_head WHERE id = 1",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            },
        )
        .map_err(ledger_store_error)?;
    Ok(AttentionLedgerHeadFacts {
        store_identity,
        epoch,
        committed_starts: u64::try_from(committed_starts).map_err(ledger_store_error)?,
        committed_resolutions: u64::try_from(committed_resolutions).map_err(ledger_store_error)?,
        enrolled,
    })
}

/// The read a host's start makes before its settling reading, outside the
/// store's write serialization: the head, the witness's reading that
/// settles nothing, and the machine's answer for them. `Some(true)` when
/// that reading already carries the ledger and the witness says it holds
/// no pending start: a witness names a ledger in that reading only with
/// both counts level and no resolution announced and uncounted, and with
/// no start pending there is nothing left for a settling reading to roll
/// forward, roll back or unseat over. `Some(false)` when the store holds
/// no witness and none is enrolled: nothing can be settled. `None` when a
/// witness is held and its unsettled reading does not carry the ledger, or
/// it holds a pending start or cannot say: the settling reading decides,
/// inside a write transaction.
#[cfg(not(target_arch = "wasm32"))]
fn continuity_settled_by_a_read_in(
    conn: &Connection,
    witness: Option<&dyn AttentionContinuityWitness>,
) -> Result<Option<bool>, AttentionLedgerError> {
    let ledger_epoch = require_ledger_epoch(conn)?;
    let head = ledger_head_facts(conn)?;
    let Some(witness) = witness else {
        if head.enrolled {
            return Err(AttentionLedgerError::WitnessNotHeld);
        }
        return Ok(Some(ledger_continuity_carried(
            ContinuityObservation {
                reading: AttentionContinuityReading::names_nothing(),
                ledger_starts: head.committed_starts,
                ledger_resolutions: head.committed_resolutions,
            },
            ledger_epoch,
        )?));
    };
    let reading = witness.observed_reading(&ConnectionLedgerView {
        conn,
        head: head.clone(),
    });
    let carried = ledger_continuity_carried(
        ContinuityObservation {
            reading,
            ledger_starts: head.committed_starts,
            ledger_resolutions: head.committed_resolutions,
        },
        ledger_epoch,
    )?;
    Ok((carried && !witness.start_pending()).then_some(true))
}

/// The durable store's settling reading for a host's start, inside the
/// caller's write transaction: the head, the witness's settling reading,
/// and the machine's answer for them. Nothing is written to the ledger.
#[cfg(not(target_arch = "wasm32"))]
fn settle_continuity_in(
    conn: &Connection,
    witness: Option<&dyn AttentionContinuityWitness>,
) -> Result<bool, AttentionLedgerError> {
    let ledger_epoch = require_ledger_epoch(conn)?;
    let head = ledger_head_facts(conn)?;
    if head.enrolled && witness.is_none() {
        return Err(AttentionLedgerError::WitnessNotHeld);
    }
    let reading = match witness {
        Some(witness) => witness.reading(&ConnectionLedgerView {
            conn,
            head: head.clone(),
        }),
        None => AttentionContinuityReading::names_nothing(),
    };
    Ok(ledger_continuity_carried(
        ContinuityObservation {
            reading,
            ledger_starts: head.committed_starts,
            ledger_resolutions: head.committed_resolutions,
        },
        ledger_epoch,
    )?)
}

/// The head of a read of the durable ledger's records: the ledger's epoch
/// and the continuity observation, taken with the witness's reading that
/// settles nothing. Refused typed before any row: no ledger, a handle with
/// no witness on an enrolled ledger, a witness that holds a resolution it
/// has not counted yet, and a ledger the machine says the witness does not
/// carry.
#[cfg(not(target_arch = "wasm32"))]
fn carried_continuity_for_a_read_in(
    conn: &Connection,
    witness: Option<&dyn AttentionContinuityWitness>,
) -> Result<(u64, ContinuityObservation), AttentionLedgerError> {
    let ledger_epoch = require_ledger_epoch(conn)?;
    let head = ledger_head_facts(conn)?;
    if head.enrolled && witness.is_none() {
        return Err(AttentionLedgerError::WitnessNotHeld);
    }
    let reading = match witness {
        Some(witness) => witness.observed_reading(&ConnectionLedgerView {
            conn,
            head: head.clone(),
        }),
        None => AttentionContinuityReading::names_nothing(),
    };
    let continuity = ContinuityObservation {
        reading,
        ledger_starts: head.committed_starts,
        ledger_resolutions: head.committed_resolutions,
    };
    if continuity.reading.not_settled_yet_at(ledger_epoch) {
        return Err(AttentionLedgerError::AnnouncementOutstanding);
    }
    if !ledger_continuity_carried(continuity, ledger_epoch)? {
        return Err(AttentionLedgerError::ContinuityNotCarried);
    }
    Ok((ledger_epoch, continuity))
}

/// The durable store's listing of the namespaces that hold ledger rows,
/// inside one read transaction, in the order of their realm and namespace:
/// each with its count of rows and of rows no reconciliation can take (the
/// binding or its item is gone, or the row names another item or target
/// than its binding's). Refused as reading the records is.
#[cfg(not(target_arch = "wasm32"))]
fn ledger_namespaces_in(
    conn: &Connection,
    witness: Option<&dyn AttentionContinuityWitness>,
) -> Result<Vec<AttentionLedgerNamespace>, AttentionLedgerError> {
    carried_continuity_for_a_read_in(conn, witness)?;
    let mut statement = conn
        .prepare(
            "SELECT realm_id, namespace, binding_id, item_id, target_key
             FROM workgraph_attention_weighing
             ORDER BY realm_id ASC, namespace ASC, binding_id ASC",
        )
        .map_err(ledger_store_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(ledger_store_error)?;
    let mut listed = Vec::new();
    for row in rows {
        let (realm_id, namespace, binding_id, item_id, target_key) =
            row.map_err(ledger_store_error)?;
        let namespace = WorkNamespace::new(namespace)?;
        let binding_id = WorkAttentionBindingId::new(binding_id)?;
        let reachable = match select_attention(conn, &realm_id, &namespace, &binding_id)? {
            Some(binding) => {
                let work_ref = &binding.work_ref;
                select_item(
                    conn,
                    &work_ref.realm_id,
                    &work_ref.namespace,
                    &work_ref.item_id,
                )?
                .is_some()
                    && row_names_binding(&item_id, &target_key, &binding)
            }
            None => false,
        };
        count_ledger_row(&mut listed, &realm_id, &namespace, reachable);
    }
    Ok(listed)
}

/// The durable store's read of the records the machine would take a
/// reconciliation on under `scope`, inside one read transaction: the
/// ledger's rows of the namespace in the order of their binding ids. The
/// witness is read with the reading that settles nothing. On an enrolled
/// ledger a handle with no witness is refused; a ledger the witness does
/// not carry lists nothing and says so; a row that cannot be read is an
/// error, never a record left out; a row whose binding or item is gone is
/// no act's to reconcile and is left out.
#[cfg(not(target_arch = "wasm32"))]
fn records_awaiting_in(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    scope: attention_dsl::AttentionReconciliationScope,
    now: DateTime<Utc>,
    witness: Option<&dyn AttentionContinuityWitness>,
) -> Result<Vec<AttentionRecordAwaiting>, AttentionLedgerError> {
    let (ledger_epoch, continuity) = carried_continuity_for_a_read_in(conn, witness)?;
    let mut statement = conn
        .prepare(
            "SELECT binding_id, item_id, target_key, epoch, row_revision, weighing_json,
                    marked_by_json
             FROM workgraph_attention_weighing
             WHERE realm_id = ?1 AND namespace = ?2
             ORDER BY binding_id ASC",
        )
        .map_err(ledger_store_error)?;
    let rows = statement
        .query_map(params![realm_id, namespace.as_str()], |row| {
            let binding_id: String = row.get(0)?;
            let raw: RawLedgerRow = (
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            );
            Ok((binding_id, raw))
        })
        .map_err(ledger_store_error)?;
    let mut awaiting = Vec::new();
    for row in rows {
        let (binding_id, raw) = row.map_err(ledger_store_error)?;
        let row = match parse_ledger_row(&binding_id, raw) {
            Ok(row) => row,
            Err(detail) => {
                return Err(AttentionLedgerError::UnreadableRow { binding_id, detail });
            }
        };
        let binding_id = WorkAttentionBindingId::new(binding_id)?;
        let Some(binding) = select_attention(conn, realm_id, namespace, &binding_id)? else {
            continue;
        };
        let work_ref = &binding.work_ref;
        let Some(item) = select_item(
            conn,
            &work_ref.realm_id,
            &work_ref.namespace,
            &work_ref.item_id,
        )?
        else {
            continue;
        };
        let scene = weighing_scene(&binding, &item, Some(&row), ledger_epoch, now)?
            .with_continuity(continuity)?;
        if !scene.continuity_carried {
            return Err(AttentionLedgerError::ContinuityNotCarried);
        }
        if let Some(record) = record_awaiting(&scene, scope)? {
            awaiting.push(record);
        }
    }
    Ok(awaiting)
}

/// The durable ledger as the witness reads it, inside the calling
/// transaction.
#[cfg(not(target_arch = "wasm32"))]
struct ConnectionLedgerView<'a> {
    conn: &'a Connection,
    head: AttentionLedgerHeadFacts,
}

#[cfg(not(target_arch = "wasm32"))]
impl AttentionLedgerView for ConnectionLedgerView<'_> {
    fn head(&self) -> AttentionLedgerHeadFacts {
        self.head.clone()
    }

    fn binding_starts(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Option<u64> {
        match select_ledger_row(self.conn, realm_id, namespace, binding_id.as_str()) {
            Ok(row) => row.map(|row| row.weighing.starts),
            Err(error) => {
                tracing::warn!(
                    binding_id = %binding_id,
                    ?error,
                    "the continuity witness asked for a ledger row that cannot be read"
                );
                None
            }
        }
    }
}

/// The answer of the opted-in creation for a ledger that exists, from its
/// head as one read took it: found when a witness is enrolled for it,
/// refused as closed when none is.
#[cfg(not(target_arch = "wasm32"))]
fn existing_ledger_for_an_opted_in_host(
    head: Result<AttentionLedgerHeadFacts, AttentionLedgerError>,
) -> Result<Result<AttentionEnrolledLedger, AttentionLedgerNotEnrolled>, WorkGraphError> {
    match head {
        Ok(head) if head.enrolled => Ok(Ok(AttentionEnrolledLedger::Existed)),
        Ok(_) => Ok(Err(AttentionLedgerNotEnrolled::ExistsClosed)),
        Err(AttentionLedgerError::UnknownLedgerVersion { version }) => {
            Ok(Err(AttentionLedgerNotEnrolled::UnknownVersion { version }))
        }
        Err(AttentionLedgerError::Store(error)) => Err(*error),
        Err(other) => Err(WorkGraphError::Store(format!(
            "the attention weighing ledger's head cannot be read: {other:?}"
        ))),
    }
}

/// What kind of act a weighing call is, for the witness and the head.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WeighingAct<'a> {
    /// A mark: it asks no witness and moves no count.
    Mark,
    /// A mark that names its writer: a mark, and the row it writes keeps
    /// the name beside the marked revision.
    NamedMark { writer: &'a AttentionWriter },
    /// A decision: it reads the witness, tells it of a start before the
    /// commit and keeps the start's hand-over target.
    Decision { handover_target: &'a str },
    /// The ask whether an attempt may be handed over again: it reads the
    /// witness as a decision does and writes nothing to the ledger.
    Attempt,
    /// A completion, a withdrawal, an incomplete end or a reconciliation:
    /// it raises the ledger's count of resolutions.
    Resolution,
}

/// One weighing call's arguments.
#[cfg(not(target_arch = "wasm32"))]
struct WeighingCall<'a> {
    realm_id: &'a str,
    namespace: &'a WorkNamespace,
    binding_id: &'a WorkAttentionBindingId,
    now: DateTime<Utc>,
    act: WeighingAct<'a>,
    witness: Option<&'a dyn AttentionContinuityWitness>,
}

/// What a weighing call announced to the witness, and whether its
/// transaction is known to have committed.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct LedgerMovement {
    /// The start the witness holds an intent for, and the ledger's count of
    /// committed starts once it is committed.
    intended_start: Option<(AttentionAttemptId, u64)>,
    /// The resolution the witness holds an intent for: the ledger's count
    /// of committed resolutions once it is committed.
    intended_resolution: Option<u64>,
    /// The transaction's commit call answered Ok.
    committed: bool,
}

/// What a row makes of the next ledger commit call on its thread: the two
/// ways a commit call fails, which its caller cannot tell apart.
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForcedCommitFailure {
    /// The call fails and nothing was committed.
    BeforeItCommits,
    /// The transaction is committed and the call still answers a failure.
    AfterItCommitted,
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static FORCED_COMMIT_FAILURE: std::cell::Cell<Option<ForcedCommitFailure>> =
        const { std::cell::Cell::new(None) };
}

/// Make the next ledger commit call on this thread fail as `how`. For the
/// rows of this crate only: the one seam through which a row, of this
/// module or of a caller's, meets `AttentionLedgerError::CommitNotKnown`.
/// The storage engine is not made to fail.
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fail_the_next_ledger_commit_call(how: ForcedCommitFailure) {
    FORCED_COMMIT_FAILURE.with(|forced| forced.set(Some(how)));
}

/// Whether the failure a row asked for was taken by a commit call: `false`
/// while it still waits, so a row can tell that the act it meant reached
/// its commit.
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn forced_ledger_commit_failure_is_spent() -> bool {
    FORCED_COMMIT_FAILURE.with(std::cell::Cell::get).is_none()
}

/// Commit a transaction of the ledger. A failed commit call says nothing
/// about whether the transaction committed, so its answer is the one
/// ledger error that says so (`AttentionLedgerError::CommitNotKnown`)
/// and never the store failure every other storage error maps to.
#[cfg(not(target_arch = "wasm32"))]
fn commit_ledger(tx: Transaction<'_>) -> Result<(), AttentionLedgerError> {
    commit_ledger_call(tx).map_err(|detail| AttentionLedgerError::CommitNotKnown { detail })
}

/// The commit call itself, for every transaction of the ledger: `Err` holds
/// the storage engine's text of a call that failed, after which whether the
/// transaction committed is not known. Each caller gives it the typed
/// answer of its own error type; none maps it to a store failure.
#[cfg(not(target_arch = "wasm32"))]
fn commit_ledger_call(tx: Transaction<'_>) -> Result<(), String> {
    #[cfg(test)]
    match FORCED_COMMIT_FAILURE.with(std::cell::Cell::take) {
        Some(ForcedCommitFailure::BeforeItCommits) => {
            drop(tx);
            return Err("a row failed the commit call before it committed".to_string());
        }
        Some(ForcedCommitFailure::AfterItCommitted) => {
            tx.commit().map_err(|error| error.to_string())?;
            return Err("a row failed the commit call after it committed".to_string());
        }
        None => {}
    }
    tx.commit().map_err(|error| error.to_string())
}

/// End a weighing call's transaction. An answer that is an error commits
/// nothing: the witness's intents are withdrawn first, while the
/// transaction, and with it the store's write serialization, is still
/// held. Otherwise the transaction is committed. When the commit call
/// fails, whether it committed is not known: the answer is
/// `CommitNotKnown`, nothing is told to the
/// witness, its intents stay, and its next reading settles them against
/// what the ledger holds.
#[cfg(not(target_arch = "wasm32"))]
fn end_weighing<T>(
    tx: Transaction<'_>,
    witness: Option<&dyn AttentionContinuityWitness>,
    movement: &mut LedgerMovement,
    answer: Result<T, AttentionLedgerError>,
) -> Result<T, AttentionLedgerError> {
    match answer {
        Err(error) => {
            if let Some(witness) = witness {
                if let Some((attempt, _)) = movement.intended_start.take() {
                    witness.start_not_committed(&attempt);
                }
                if let Some(resolutions_after) = movement.intended_resolution.take() {
                    witness.resolution_not_committed(resolutions_after);
                }
            }
            drop(tx);
            Err(error)
        }
        Ok(answer) => {
            commit_ledger(tx)?;
            movement.committed = true;
            Ok(answer)
        }
    }
}

/// Tell the witness of what a weighing call committed. Its refusal of a
/// committed start turns the answer into an error, so that nothing is
/// handed over; its refusal of a committed resolution undoes nothing.
#[cfg(not(target_arch = "wasm32"))]
fn tell_witness<T>(
    witness: Option<&dyn AttentionContinuityWitness>,
    movement: LedgerMovement,
    answer: Result<T, AttentionLedgerError>,
) -> Result<T, AttentionLedgerError> {
    let Some(witness) = witness else {
        return answer;
    };
    if !movement.committed {
        return answer;
    }
    if let Some((attempt, starts_after)) = movement.intended_start {
        witness
            .start_committed(&attempt, starts_after)
            .map_err(witness_refused)?;
    }
    if let Some(resolutions_after) = movement.intended_resolution
        && let Err(detail) = witness.resolutions_committed(resolutions_after)
    {
        tracing::warn!(
            %detail,
            "the continuity witness did not take a committed resolution: a count it could not write is found at its next reading, a count it never heard announced unseats it"
        );
    }
    answer
}

/// One weighing call over the durable store: one reading of the binding,
/// the item, the ledger row and the ledger's head, one answer, and the row
/// written with a compare-and-set on its revision. A decision also reads
/// the host's continuity witness here and tells it of a start it is about
/// to commit; a resolution raises the head's count of resolutions.
#[cfg(not(target_arch = "wasm32"))]
fn weigh_in_transaction<T>(
    conn: &Connection,
    call: &WeighingCall<'_>,
    movement: &mut LedgerMovement,
    weigh: impl FnOnce(&WeighingScene) -> Result<(T, Option<AttentionWeighing>), AttentionLedgerError>,
) -> Result<T, AttentionLedgerError> {
    let WeighingCall {
        realm_id,
        namespace,
        binding_id,
        now,
        act,
        witness,
    } = *call;
    let ledger_epoch = require_ledger_epoch(conn)?;
    let binding = select_attention(conn, realm_id, namespace, binding_id)?.ok_or_else(|| {
        WorkGraphError::AttentionNotFound {
            realm_id: realm_id.to_string(),
            namespace: namespace.clone(),
            binding_id: binding_id.clone(),
        }
    })?;
    let work_ref = &binding.work_ref;
    let item = select_item(
        conn,
        &work_ref.realm_id,
        &work_ref.namespace,
        &work_ref.item_id,
    )?
    .ok_or_else(|| WorkGraphError::NotFound {
        realm_id: work_ref.realm_id.clone(),
        namespace: work_ref.namespace.clone(),
        id: work_ref.item_id.clone(),
    })?;
    let row = select_ledger_row(conn, realm_id, namespace, binding_id.as_str())?;
    let head = ledger_head_facts(conn)?;
    if matches!(act, WeighingAct::Resolution | WeighingAct::Attempt)
        && head.enrolled
        && witness.is_none()
    {
        // On an enrolled ledger a resolution is the witness holder's act,
        // and so is the ask whether an attempt may be handed over again: a
        // handle that could not record a turn's end does not run it.
        return Err(AttentionLedgerError::WitnessNotHeld);
    }
    let handover_target = match &row {
        Some(row) => conn
            .query_row(
                "SELECT handover_target FROM workgraph_attention_weighing_handover
                 WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3 AND starts = ?4",
                params![
                    realm_id,
                    namespace.as_str(),
                    binding_id.as_str(),
                    ledger_number(row.weighing.starts)?
                ],
                |found| found.get::<_, String>(0),
            )
            .optional()
            .map_err(ledger_store_error)?,
        None => None,
    };
    let mut scene = weighing_scene(&binding, &item, row.as_ref(), ledger_epoch, now)?
        .with_handover_target(handover_target);
    if !matches!(act, WeighingAct::Mark | WeighingAct::NamedMark { .. }) {
        // The witness is read at the head of the act's own transaction,
        // with the ledger as it stands for this act: a decision, the ask
        // about an attempt, and every resolution. A resolution that did not
        // read it could bring the counts level again after the state was
        // put back. A store with no witness names nothing.
        let reading = match witness {
            Some(witness) => witness.reading(&ConnectionLedgerView {
                conn,
                head: head.clone(),
            }),
            None => AttentionContinuityReading::names_nothing(),
        };
        scene = scene.with_continuity(ContinuityObservation {
            reading,
            ledger_starts: head.committed_starts,
            ledger_resolutions: head.committed_resolutions,
        })?;
    }
    let (answer, written) = weigh(&scene)?;
    if let Some(weighing) = written {
        let starts = weighing.starts > scene.weighing.starts;
        if starts && let Some(witness) = witness {
            // The witness is told of the start before the ledger commits it.
            let attempt = AttentionAttemptId {
                realm_id: realm_id.to_string(),
                namespace: namespace.clone(),
                binding_id: binding_id.clone(),
                starts: weighing.starts,
            };
            let starts_after = head.committed_starts + 1;
            witness
                .intend_start(&attempt, starts_after)
                .map_err(witness_refused)?;
            movement.intended_start = Some((attempt, starts_after));
        }
        if act == WeighingAct::Resolution
            && let Some(witness) = witness
        {
            // The witness is told of the resolution before the ledger
            // writes it.
            let resolutions_after = head.committed_resolutions + 1;
            witness
                .intend_resolution(resolutions_after)
                .map_err(witness_refused)?;
            movement.intended_resolution = Some(resolutions_after);
        }
        let writer = match act {
            WeighingAct::NamedMark { writer } => Some(writer),
            _ => None,
        };
        let next = next_row_written_by(&binding, row.as_ref(), weighing, ledger_epoch, writer);
        write_ledger_row(
            conn,
            realm_id,
            namespace,
            binding_id.as_str(),
            &next,
            row.as_ref().map(|row| row.row_revision),
            now,
        )?;
        // Only a start raises a record's count: the ledger's own count of
        // committed starts rises with it, in this transaction.
        if starts {
            conn.execute(
                "UPDATE workgraph_attention_weighing_head
                    SET committed_starts = committed_starts + 1 WHERE id = 1",
                [],
            )
            .map_err(ledger_store_error)?;
            // The target the turn will be handed to is kept with the start.
            if let WeighingAct::Decision { handover_target } = act {
                conn.execute(
                    "INSERT INTO workgraph_attention_weighing_handover
                        (realm_id, namespace, binding_id, starts, handover_target, at_utc)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        realm_id,
                        namespace.as_str(),
                        binding_id.as_str(),
                        ledger_number(weighing.starts)?,
                        handover_target,
                        now.to_rfc3339(),
                    ],
                )
                .map_err(ledger_store_error)?;
            }
        }
        // And every resolution raises the count of committed resolutions.
        if act == WeighingAct::Resolution {
            conn.execute(
                "UPDATE workgraph_attention_weighing_head
                    SET committed_resolutions = committed_resolutions + 1 WHERE id = 1",
                [],
            )
            .map_err(ledger_store_error)?;
        }
    }
    Ok(answer)
}

#[cfg(not(target_arch = "wasm32"))]
impl SqliteWorkGraphStore {
    /// Give this store's file its weighing ledger, once: the ledger's own
    /// schema domain and then the ledger itself, by an explicit call;
    /// opening the store never does. The creation is one transaction that
    /// mints the ledger's identity, enrolls the witness this store holds
    /// for that identity and commits the head with that fact. A store that
    /// holds no witness, or whose witness refuses, gets its ledger closed:
    /// it starts nothing until a declared restore. An existing ledger is
    /// left as it is and is enrolled by a declared restore only. A failed
    /// commit call answers `AttentionLedgerError::CommitNotKnown`: whether
    /// the ledger was created is then not known, and the head is read again.
    pub(crate) fn ensure_attention_weighing_ledger(
        &self,
    ) -> Result<AttentionLedgerCreation, AttentionLedgerError> {
        let witness = self.attention_continuity_witness();
        self.with_connection(|conn| {
            meerkat_sqlite::apply_domain_migrations(conn, &ATTENTION_WEIGHING_DOMAIN)
                .map_err(ledger_store_error)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(ledger_store_error)?;
            let creation = create_ledger_in_transaction(&tx, witness)?;
            // A failed commit call: whether the ledger was created is not
            // known, and that is the answer, never a store failure.
            Ok(commit_ledger(tx).map(|()| creation))
        })?
    }

    /// The creation for a host that opted in to starting attention turns.
    /// It answers `Ok` only for a ledger a continuity witness is enrolled
    /// for, and a typed refusal otherwise, so a host can never read "fine"
    /// from a ledger that is closed.
    ///
    /// A handle that holds no witness is refused before anything is read
    /// or written, whatever the file holds, and a ledger of a version this
    /// binary does not know is refused as that before the ledger's schema
    /// is touched.
    ///
    /// A FIRST creation is committed only with the witness enrolled. When
    /// the witness refuses the enrollment, no ledger is created: a refused
    /// start
    /// leaves no closed ledger behind and the next start meets the same
    /// refusal, where a ledger created closed would let it pass and wait
    /// for a declared restore that nothing calls for. "No ledger" is what
    /// it means: the ledger's empty tables and its schema domain are in
    /// the file from then on, and every read of the head answers that
    /// there is no ledger.
    ///
    /// An existing ledger is left as it is, and is refused as closed when
    /// no witness is enrolled for it. A file that holds rows of an earlier
    /// ledger whose head was lost still gets its closed head, committed,
    /// and that is a refusal too: the declared restore opens such a ledger.
    ///
    /// Enrolled is not carried: a ledger that was put back is enrolled and
    /// closed. Whether the witness carries the ledger now is
    /// `settle_attention_continuity`'s answer, which a host reads at the
    /// same start.
    ///
    /// It reads first. A ledger that exists is answered from a read, with
    /// no write transaction: a later start of a host waits for nobody's
    /// write lock here. The write transaction is taken only when the file
    /// has no ledger yet, and what the file holds is read again inside it.
    ///
    /// A ledger of an earlier version is migrated here, once, before the
    /// head is read: the next start finds this binary's version and only
    /// reads. A handle that never makes this call reads such a ledger as
    /// `AttentionLedgerError::EarlierLedgerVersion` and writes nothing.
    pub(crate) fn ensure_attention_weighing_ledger_enrolled(
        &self,
    ) -> Result<AttentionEnrolledLedger, AttentionLedgerNotEnrolled> {
        let Some(witness) = self.attention_continuity_witness() else {
            return Err(AttentionLedgerNotEnrolled::NoWitnessHeld);
        };
        self.with_connection(|conn| {
            match ledger_head(conn) {
                // Before the schema is touched: the shared migration refuses
                // a later version as a storage failure, which is not what
                // it is.
                LedgerHead::UnknownVersion { version } => {
                    return Ok(Err(AttentionLedgerNotEnrolled::UnknownVersion { version }));
                }
                // The ledger exists: its head is read and nothing is
                // written.
                LedgerHead::Current { .. } => {
                    let read = conn.transaction().map_err(ledger_store_error)?;
                    return existing_ledger_for_an_opted_in_host(ledger_head_facts(&read));
                }
                // No ledger yet, or a ledger of an earlier version: the
                // shared migration brings the schema to this binary's
                // version, once, and the head is read again below.
                LedgerHead::Absent | LedgerHead::Earlier { .. } | LedgerHead::Unreadable { .. } => {
                }
            }
            meerkat_sqlite::apply_domain_migrations(conn, &ATTENTION_WEIGHING_DOMAIN)
                .map_err(ledger_store_error)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(ledger_store_error)?;
            let holds_earlier_rows: bool = tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM workgraph_attention_weighing)",
                    [],
                    |row| row.get(0),
                )
                .map_err(ledger_store_error)?;
            Ok(match create_ledger_in_transaction(&tx, Some(witness))? {
                // Another writer created it between the read and this
                // transaction.
                AttentionLedgerCreation::Existed => {
                    return existing_ledger_for_an_opted_in_host(ledger_head_facts(&tx));
                }
                // A failed commit call, here and below: whether the head
                // was created is not known, and that is the answer.
                AttentionLedgerCreation::CreatedEnrolled => match commit_ledger_call(tx) {
                    Ok(()) => Ok(AttentionEnrolledLedger::Created),
                    Err(detail) => Err(AttentionLedgerNotEnrolled::CommitNotKnown { detail }),
                },
                AttentionLedgerCreation::CreatedClosed { .. } if holds_earlier_rows => {
                    match commit_ledger_call(tx) {
                        Ok(()) => Err(AttentionLedgerNotEnrolled::CreatedClosedOverEarlierRows),
                        Err(detail) => Err(AttentionLedgerNotEnrolled::CommitNotKnown { detail }),
                    }
                }
                // A first creation the witness refused: the transaction is
                // let go and no ledger is created.
                AttentionLedgerCreation::CreatedClosed { witness_refusal } => {
                    Err(AttentionLedgerNotEnrolled::WitnessRefused {
                        reason: witness_refusal
                            .unwrap_or_else(|| "the witness gave no reason".to_string()),
                    })
                }
            })
        })
        .map_err(|error| AttentionLedgerNotEnrolled::Store(Box::new(error)))?
    }

    /// The start of a host that opted in to starting attention turns, as
    /// one answer: the creation for such a host, then the settling reading.
    /// `Taken` only for a ledger a witness is enrolled for and carries now.
    /// A ledger that exists with no witness enrolled, a ledger created
    /// closed over the rows of an earlier one and a ledger the witness does
    /// not carry are each a state of the ledger and not a failure of the
    /// start: the host goes on with attention turns closed, and the answer
    /// says so, typed, with the reason. Everything else fails the start and
    /// is the refusal: no witness on the handle, a witness that refused the
    /// enrollment, a ledger of a version this binary does not know, a
    /// storage failure. A later start of an enrolled ledger the witness
    /// carries only reads.
    pub(crate) fn start_attention_ledger_for_an_opted_in_host(
        &self,
    ) -> Result<super::AttentionLedgerHostStartOutcome, AttentionLedgerNotEnrolled> {
        use super::AttentionLedgerHostStartOutcome as Outcome;
        use super::AttentionTurnsClosed as Closed;
        match self.ensure_attention_weighing_ledger_enrolled() {
            Ok(AttentionEnrolledLedger::Created | AttentionEnrolledLedger::Existed) => {}
            Err(AttentionLedgerNotEnrolled::ExistsClosed) => {
                return Ok(Outcome::TakenAttentionTurnsClosed {
                    reason: Closed::LedgerExistsClosed,
                });
            }
            Err(AttentionLedgerNotEnrolled::CreatedClosedOverEarlierRows) => {
                return Ok(Outcome::TakenAttentionTurnsClosed {
                    reason: Closed::LedgerCreatedClosedOverEarlierRows,
                });
            }
            Err(refusal) => return Err(refusal),
        }
        match self.settle_attention_continuity() {
            Ok(true) => Ok(Outcome::Taken),
            Ok(false) => Ok(Outcome::TakenAttentionTurnsClosed {
                reason: Closed::ContinuityNotCarried,
            }),
            Err(AttentionLedgerError::UnknownLedgerVersion { version }) => {
                Err(AttentionLedgerNotEnrolled::UnknownVersion { version })
            }
            Err(AttentionLedgerError::WitnessNotHeld) => {
                Err(AttentionLedgerNotEnrolled::NoWitnessHeld)
            }
            Err(AttentionLedgerError::Store(error)) => {
                Err(AttentionLedgerNotEnrolled::Store(error))
            }
            // Never folded into the store failure below.
            Err(AttentionLedgerError::CommitNotKnown { detail }) => {
                Err(AttentionLedgerNotEnrolled::CommitNotKnown { detail })
            }
            Err(other) => Err(AttentionLedgerNotEnrolled::Store(Box::new(
                WorkGraphError::Store(format!(
                    "the settling reading of the attention weighing ledger failed: {other:?}"
                )),
            ))),
        }
    }

    /// Give this store the host's continuity witness of its file's ledger.
    /// A store takes one witness, once.
    pub(crate) fn hold_attention_continuity_witness(
        &self,
        witness: Arc<dyn AttentionContinuityWitness>,
    ) -> Result<(), WorkGraphError> {
        self.attention_continuity_witness.set(witness).map_err(|_| {
            WorkGraphError::Store(
                "this store already holds a continuity witness of its attention weighing ledger"
                    .to_string(),
            )
        })
    }

    /// Whether this store holds a continuity witness, however it was given
    /// one. A host that opted in asks it before it lets a ledger be
    /// created: a ledger created on a handle with no witness is closed
    /// until a declared restore.
    pub(crate) fn holds_attention_continuity_witness(&self) -> bool {
        self.attention_continuity_witness.get().is_some()
    }

    /// The witness this store holds.
    fn attention_continuity_witness(&self) -> Option<&dyn AttentionContinuityWitness> {
        self.attention_continuity_witness.get().map(Arc::as_ref)
    }

    /// The declared restore, for a host's restore procedure: tell the ledger
    /// that this file was put back from an older copy, before anything is
    /// started on it. Every row written before now is then of an older
    /// epoch, starts nothing and is weighed by nothing until it is
    /// reconciled, and the witness this store holds is seated on the ledger
    /// again, at the new epoch and the ledger's counts: the declared
    /// restore is the one act that does. Returns the new epoch, or `None`
    /// when the file has no ledger and there is nothing to close. Nothing
    /// inside a file can tell a copy of the whole state from an ordinary
    /// restart; a restore that is not declared is detected only where the
    /// witness's counts and the ledger's differ.
    pub fn declare_attention_ledger_restored(&self) -> Result<Option<u64>, WorkGraphError> {
        match self.declare_attention_weighing_restored() {
            Ok(epoch) => Ok(Some(epoch)),
            Err(AttentionLedgerError::NoLedger) => Ok(None),
            Err(AttentionLedgerError::Store(error)) => Err(*error),
            Err(other) => Err(WorkGraphError::Store(format!(
                "the attention weighing ledger could not be declared restored: {other:?}"
            ))),
        }
    }

    /// Tell the ledger that this file was put back from an older copy: every
    /// row written before now is of an older epoch and is trusted by
    /// nothing. Returns the new epoch.
    pub(crate) fn declare_attention_weighing_restored(&self) -> Result<u64, AttentionLedgerError> {
        let holds_witness = self.attention_continuity_witness().is_some();
        let head = self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(ledger_store_error)?;
            let epoch = match require_ledger_epoch(&tx) {
                Ok(epoch) => epoch,
                Err(error) => return Ok(Err(error)),
            };
            // With a witness on this handle the ledger is enrolled from
            // now on, whether or not the witness can be bound below.
            tx.execute(
                "UPDATE workgraph_attention_weighing_head
                    SET epoch = ?1, enrolled = MAX(enrolled, ?2) WHERE id = 1",
                params![ledger_number(epoch + 1)?, holds_witness],
            )
            .map_err(ledger_store_error)?;
            // The boundary moves with the restore: an item whose record
            // the copy does not hold is not new, so every item of the file
            // is behind it.
            tx.execute(
                "INSERT OR IGNORE INTO workgraph_attention_weighing_older_items
                    (realm_id, namespace, item_id)
                 SELECT realm_id, namespace, item_id FROM workgraph_items",
                [],
            )
            .map_err(ledger_store_error)?;
            let head = match ledger_head_facts(&tx) {
                Ok(head) => head,
                Err(error) => return Ok(Err(error)),
            };
            // A failed commit call: whether the epoch was raised is not
            // known, and the witness is not reseated on this answer.
            if let Err(error) = commit_ledger(tx) {
                return Ok(Err(error));
            }
            Ok(Ok(head))
        })??;
        if let Some(witness) = self.attention_continuity_witness() {
            // The epoch is raised whether or not the witness can be seated:
            // an unseated witness carries nothing, so nothing starts.
            witness.reseat(&head).map_err(witness_refused)?;
        }
        Ok(head.epoch)
    }

    /// One weighing call in one transaction, and the witness told what
    /// became of it.
    fn weigh<T>(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        now: DateTime<Utc>,
        act: WeighingAct<'_>,
        weigh: impl FnOnce(
            &WeighingScene,
        ) -> Result<(T, Option<AttentionWeighing>), AttentionLedgerError>,
    ) -> Result<T, AttentionLedgerError> {
        let witness = self.attention_continuity_witness();
        let call = WeighingCall {
            realm_id,
            namespace,
            binding_id,
            now,
            act,
            witness,
        };
        let mut movement = LedgerMovement::default();
        let answer = self
            .with_connection(|conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(ledger_store_error)?;
                let answer = weigh_in_transaction(&tx, &call, &mut movement, weigh);
                Ok(end_weighing(tx, witness, &mut movement, answer))
            })
            .unwrap_or_else(|error| Err(error.into()));
        tell_witness(witness, movement, answer)
    }

    /// The mark: see `mark_in`. `written_by` is who made the write, as the
    /// caller read it from the commit's origin.
    pub(crate) fn mark_attention_unweighed_at(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
        written_by: AttentionWriteAttribution,
        now: DateTime<Utc>,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let act = match written_by.writer() {
            Some(writer) => WeighingAct::NamedMark { writer },
            None => WeighingAct::Mark,
        };
        self.weigh(realm_id, namespace, binding_id, now, act, |scene| {
            let marked = mark_in(scene, expected_binding_revision, &written_by)?;
            Ok((marked, Some(marked)))
        })
    }

    pub(crate) fn decide_attention_turn_start_at(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        offer: AttentionTurnStartOffer,
        now: DateTime<Utc>,
    ) -> Result<AttentionTurnStartDecision, AttentionLedgerError> {
        if !offer.turn_starts_enabled
            && let Some(decision) =
                self.decide_with_no_ledger(realm_id, namespace, binding_id, &offer, now)?
        {
            return Ok(decision);
        }
        let act = WeighingAct::Decision {
            handover_target: offer.handover_target.as_str(),
        };
        self.weigh(realm_id, namespace, binding_id, now, act, |scene| {
            decide_in(scene, &offer).map_err(AttentionLedgerError::from)
        })
    }

    /// The decision of a file with no ledger while the host's switch is
    /// off, or `None` when the file has a ledger. The machine's answer then
    /// needs no ledger fact (opted out for an Active binding, not active
    /// for any other), and nothing is read from or written to a ledger.
    /// With the switch on, a file with no ledger answers `NoLedger`.
    fn decide_with_no_ledger(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        offer: &AttentionTurnStartOffer,
        now: DateTime<Utc>,
    ) -> Result<Option<AttentionTurnStartDecision>, AttentionLedgerError> {
        let decision = self.with_connection(|conn| {
            if ledger_head(conn) != LedgerHead::Absent {
                return Ok(None);
            }
            let binding =
                select_attention(conn, realm_id, namespace, binding_id)?.ok_or_else(|| {
                    WorkGraphError::AttentionNotFound {
                        realm_id: realm_id.to_string(),
                        namespace: namespace.clone(),
                        binding_id: binding_id.clone(),
                    }
                })?;
            let work_ref = &binding.work_ref;
            let item = select_item(
                conn,
                &work_ref.realm_id,
                &work_ref.namespace,
                &work_ref.item_id,
            )?
            .ok_or_else(|| WorkGraphError::NotFound {
                realm_id: work_ref.realm_id.clone(),
                namespace: work_ref.namespace.clone(),
                id: work_ref.item_id.clone(),
            })?;
            let scene = weighing_scene(&binding, &item, None, 0, now)?;
            Ok(Some(decide_in(&scene, offer)?.0))
        })?;
        Ok(decision)
    }

    /// Whether one attempt may be handed over again: see
    /// `classify_attempt`. It writes nothing to the ledger; the witness is
    /// read as a decision reads it, inside a write transaction, because its
    /// reading may settle an intent. On an enrolled ledger a handle that
    /// holds no witness is answered `WitnessNotHeld`.
    pub(crate) fn classify_attention_attempt_at(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        ask: &AttentionAttemptAsk,
        now: DateTime<Utc>,
    ) -> Result<AttentionAttemptReading, AttentionLedgerError> {
        let act = WeighingAct::Attempt;
        self.weigh(realm_id, namespace, binding_id, now, act, |scene| {
            Ok((classify_attempt(scene, ask)?, None))
        })
    }

    pub(crate) fn complete_attention_turn(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
        weighed_through_item_revision: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        // The completion asks no claim, so the clock it is read at decides
        // nothing.
        let act = WeighingAct::Resolution;
        self.weigh(realm_id, namespace, binding_id, Utc::now(), act, |scene| {
            let weighed = complete_in(
                scene,
                item_revision,
                offered_starts,
                weighed_through_item_revision,
            )?;
            Ok((weighed, Some(weighed)))
        })
    }

    /// Withdraw a start whose hand-over was refused: see `withdraw_in`.
    pub(crate) fn withdraw_attention_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let act = WeighingAct::Resolution;
        self.weigh(realm_id, namespace, binding_id, Utc::now(), act, |scene| {
            let withdrawn = withdraw_in(scene, item_revision, offered_starts)?;
            Ok((withdrawn, Some(withdrawn)))
        })
    }

    /// Record that a started turn's run ended without completing: see
    /// `end_turn_in`. It is a resolution: the witness is told before the
    /// ledger writes it and of its count after.
    pub(crate) fn record_attention_turn_ended(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        end: &AttentionTurnEnd,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let act = WeighingAct::Resolution;
        self.weigh(realm_id, namespace, binding_id, Utc::now(), act, |scene| {
            let ended = end_turn_in(scene, end)?;
            Ok((ended, Some(ended)))
        })
    }

    /// Reconcile a binding's record: see `reconcile_in`. The record and the
    /// receipt are written in one transaction.
    pub(crate) fn reconcile_attention_weighing_at(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        reconciliation: &AttentionReconciliation,
        now: DateTime<Utc>,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        let witness = self.attention_continuity_witness();
        let call = WeighingCall {
            realm_id,
            namespace,
            binding_id,
            now,
            act: WeighingAct::Resolution,
            witness,
        };
        let mut movement = LedgerMovement::default();
        let answer = self
            .with_connection(|conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(ledger_store_error)?;
                let answer = weigh_in_transaction(&tx, &call, &mut movement, |scene| {
                    let (reconciled, receipt) = reconcile_in(scene, reconciliation, now)?;
                    Ok(((reconciled, receipt), Some(reconciled)))
                })
                .and_then(|(reconciled, receipt)| {
                    write_reconciliation_receipt(&tx, realm_id, namespace, &receipt)?;
                    Ok(reconciled)
                });
                Ok(end_weighing(tx, witness, &mut movement, answer))
            })
            .unwrap_or_else(|error| Err(error.into()));
        tell_witness(witness, movement, answer)
    }

    /// The records of one namespace that await a reconciliation under
    /// `scope`: see `records_awaiting_in`. One read transaction; nothing is
    /// written.
    pub(crate) fn attention_records_awaiting_reconciliation_at(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        scope: attention_dsl::AttentionReconciliationScope,
        now: DateTime<Utc>,
    ) -> Result<Vec<AttentionRecordAwaiting>, AttentionLedgerError> {
        let witness = self.attention_continuity_witness();
        self.with_connection(|conn| {
            let tx = conn.transaction().map_err(ledger_store_error)?;
            Ok(records_awaiting_in(
                &tx, realm_id, namespace, scope, now, witness,
            ))
        })?
    }

    /// The namespaces that hold ledger rows: see `ledger_namespaces_in`.
    /// One read transaction; nothing is written.
    pub(crate) fn attention_ledger_namespaces(
        &self,
    ) -> Result<Vec<AttentionLedgerNamespace>, AttentionLedgerError> {
        let witness = self.attention_continuity_witness();
        self.with_connection(|conn| {
            let tx = conn.transaction().map_err(ledger_store_error)?;
            Ok(ledger_namespaces_in(&tx, witness))
        })?
    }

    /// Every reconciliation's receipt, in the order they were made.
    pub(crate) fn attention_reconciliations(
        &self,
    ) -> Result<Vec<AttentionReconciliationReceipt>, AttentionLedgerError> {
        self.with_connection(|conn| {
            if let Err(error) = require_ledger_epoch(conn) {
                return Ok(Err(error));
            }
            let mut statement = conn
                .prepare(
                    "SELECT binding_id, item_id, item_revision, starts, reconciled_from,
                            acknowledged_incomplete_end_starts, kept_marked_item_revision,
                            principal, reason, at_utc
                     FROM workgraph_attention_weighing_reconciliation ORDER BY rowid ASC",
                )
                .map_err(ledger_store_error)?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, String>(9)?,
                    ))
                })
                .map_err(ledger_store_error)?;
            let mut receipts = Vec::new();
            for row in rows {
                let (
                    binding_id,
                    item_id,
                    item_revision,
                    starts,
                    reconciled_from,
                    acknowledged_incomplete_end_starts,
                    kept_marked_item_revision,
                    principal,
                    reason,
                    at_utc,
                ) = row.map_err(ledger_store_error)?;
                // A receipt whose time cannot be read is a store error,
                // never a receipt without a time.
                let at = DateTime::parse_from_rfc3339(&at_utc)
                    .map_err(ledger_store_error)?
                    .with_timezone(&Utc);
                receipts.push(AttentionReconciliationReceipt {
                    binding_id,
                    item_id,
                    item_revision: u64::try_from(item_revision).map_err(ledger_store_error)?,
                    starts: u64::try_from(starts).map_err(ledger_store_error)?,
                    reconciled_from: record_from_name(&reconciled_from)?,
                    acknowledged_incomplete_end_starts: u64::try_from(
                        acknowledged_incomplete_end_starts,
                    )
                    .map_err(ledger_store_error)?,
                    kept_marked_item_revision: u64::try_from(kept_marked_item_revision)
                        .map_err(ledger_store_error)?,
                    principal,
                    reason,
                    at,
                });
            }
            Ok(Ok(receipts))
        })?
    }

    /// One settling reading of the witness, for a host's start, with
    /// nothing written to the ledger. A witness that was told of a resolution
    /// and has not counted it (a process killed between the ledger's commit
    /// and the witness's count) is settled by the next decision, attempt ask
    /// or resolution; where no such act comes, the reads of the ledger's
    /// records would answer "not settled yet" for good. A host calls this once
    /// at its start, after it gave the store its witness. The answer is the
    /// machine's: whether the witness carries the ledger now.
    ///
    /// It reads first. When the witness's reading that settles nothing
    /// already carries the ledger and the witness holds no pending start,
    /// there is nothing to settle, and the answer is taken from that read
    /// with no write transaction: a later start of a host whose ledger is
    /// enrolled and settled waits for nobody's write lock. So is the
    /// answer for a store with no witness on a ledger none is enrolled
    /// for. Otherwise the settling reading is made inside the store's
    /// write serialization, as in every act: for a ledger the witness does
    /// not carry, for a witness that holds a pending start, and for a
    /// witness that cannot say whether it holds one. Such a start waits
    /// for the file's write lock once.
    pub(crate) fn settle_attention_continuity(&self) -> Result<bool, AttentionLedgerError> {
        let witness = self.attention_continuity_witness();
        self.with_connection(|conn| {
            {
                let read = conn.transaction().map_err(ledger_store_error)?;
                match continuity_settled_by_a_read_in(&read, witness) {
                    Ok(Some(carried)) => return Ok(Ok(carried)),
                    Ok(None) => {}
                    Err(error) => return Ok(Err(error)),
                }
            }
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(ledger_store_error)?;
            Ok(settle_continuity_in(&tx, witness))
        })?
    }

    /// The ledger's head: its identity, its epoch and its two store-wide
    /// counts.
    pub(crate) fn attention_ledger_head(
        &self,
    ) -> Result<AttentionLedgerHeadFacts, AttentionLedgerError> {
        self.with_connection(|conn| Ok(ledger_head_facts(conn)))?
    }

    /// The binding's ledger row as it is stored, or `None` when it has none.
    pub(crate) fn attention_ledger_row(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<AttentionLedgerRow>, AttentionLedgerError> {
        self.with_connection(|conn| {
            if let Err(error) = require_ledger_epoch(conn) {
                return Ok(Err(error));
            }
            Ok(select_ledger_row(
                conn,
                realm_id,
                namespace,
                binding_id.as_str(),
            ))
        })?
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
pub(super) mod tests {
    use std::sync::Arc;

    use chrono::{DateTime, Duration, Utc};

    use super::{
        AttentionAttemptAsk, AttentionAttemptId, AttentionContinuityReading,
        AttentionContinuityWitness, AttentionEnrolledLedger, AttentionItemWriteMark,
        AttentionLedgerCreation, AttentionLedgerError, AttentionLedgerHeadFacts,
        AttentionLedgerNotEnrolled, AttentionLedgerRow, AttentionLedgerView,
        AttentionMarkedWriteError, AttentionReconciliation, AttentionReconciliationReceipt,
        AttentionTurnEnd, AttentionTurnStartDecision, AttentionTurnStartOffer, AttentionWeighing,
        AttentionWriteAttribution, AttentionWriter, ContinuityObservation, WeighingRefusal,
        attention_dsl,
    };
    use crate::{
        AttentionBindingRequest, AttentionDelegatedAuthority, AttentionPauseRequest,
        AttentionProjectionPolicy, AttentionProjectionRequest, AttentionPruneRequest,
        AttentionReassignRequest, BreakGlassAttentionReassignRequest, ClaimWorkItemRequest,
        GoalAttentionTarget, GoalBindExistingRequest, GoalCreateRequest, MemoryWorkGraphStore,
        ObserveReadinessRequest, ReleaseWorkItemRequest, SqliteWorkGraphStore,
        UpdateWorkItemRequest, WorkAttentionBinding, WorkAttentionMachine, WorkAttentionMode,
        WorkAttentionStatus, WorkCompletionPolicy, WorkGraphError, WorkGraphEvent,
        WorkGraphMachine, WorkGraphService, WorkGraphStore, WorkItem, WorkNamespace, WorkOwner,
        WorkOwnerKey,
    };

    /// The hand-over target the rows' starts are recorded for.
    const TARGET: &str = "the member's session";

    /// The member the rows' marks name: no pursuer of any item in them.
    fn another_member() -> AttentionWriter {
        AttentionWriter::Member(WorkOwnerKey::agent("another-writer").expect("owner key"))
    }

    /// What a pursuit's mark stands for in the rows: a write the commit's
    /// origin attributes to a named member that is no pursuer of the item.
    fn anothers_write() -> AttentionWriteAttribution {
        AttentionWriteAttribution::AnotherThanAPursuer {
            writer: another_member(),
        }
    }

    /// A continuity witness kept in the row's memory: outside whatever the
    /// row copies, puts back or reopens. It follows the contract of
    /// `AttentionContinuityWitness`: one pending intent of a start, settled
    /// at a reading from the ledger's own row; the count of resolutions it
    /// was told to expect; the ledger's count taken when the ledger holds
    /// exactly that many; unseated for good once the ledger holds fewer or
    /// more, commits a count that was never announced, counts other starts
    /// than the witness after the pending start is settled, or leaves a
    /// start the settling could not settle. Its
    /// reading that settles nothing names nothing, and says so, while a
    /// resolution it was told of is not counted. A
    /// row can make its next call of one kind fail (for a call with no
    /// answer: be lost, as when the process dies before it), and reads
    /// every call the ledger made.
    #[derive(Default)]
    pub(crate) struct KeptWitness {
        state: std::sync::Mutex<KeptState>,
    }

    #[derive(Default)]
    struct KeptState {
        /// The identity and the epoch of the ledger it is seated on.
        seated: Option<(String, u64)>,
        starts: u64,
        resolutions: u64,
        /// The count of resolutions the ledger announced, at least
        /// `resolutions`.
        announced: u64,
        pending: Option<(AttentionAttemptId, u64)>,
        unseated: bool,
        /// The call that fails next, once.
        refuse_next: Option<&'static str>,
        calls: Vec<&'static str>,
    }

    impl KeptState {
        /// Record the call; say whether the row made it fail.
        fn called(&mut self, call: &'static str) -> Result<(), String> {
            self.calls.push(call);
            if self.refuse_next == Some(call) {
                self.refuse_next = None;
                return Err(format!("the row made {call} fail"));
            }
            Ok(())
        }

        fn seat_on(&mut self, head: &AttentionLedgerHeadFacts) {
            self.seated = Some((head.store_identity.clone(), head.epoch));
            self.starts = head.committed_starts;
            self.resolutions = head.committed_resolutions;
            self.announced = head.committed_resolutions;
            self.pending = None;
            self.unseated = false;
        }

        fn values(&self, head: &AttentionLedgerHeadFacts) -> AttentionContinuityReading {
            match &self.seated {
                Some((identity, epoch)) if !self.unseated && identity == &head.store_identity => {
                    AttentionContinuityReading {
                        names_ledger: true,
                        epoch: *epoch,
                        starts: self.starts,
                        resolutions: self.resolutions,
                        announcement_outstanding: false,
                    }
                }
                _ => AttentionContinuityReading::names_nothing(),
            }
        }
    }

    impl KeptWitness {
        fn state(&self) -> std::sync::MutexGuard<'_, KeptState> {
            self.state.lock().expect("the witness's state")
        }

        /// Put the witness on a head of the row's making: what a witness
        /// of another ledger, or of an earlier life of this one, holds.
        pub(crate) fn seat_on(&self, head: &AttentionLedgerHeadFacts) {
            self.state().seat_on(head);
        }

        pub(crate) fn refuse_next(&self, call: &'static str) {
            self.state().refuse_next = Some(call);
        }

        /// Every call the ledger made, in order.
        pub(crate) fn calls(&self) -> String {
            self.state().calls.join(" ")
        }

        /// The witness's counts of committed starts and of resolutions.
        pub(crate) fn counts(&self) -> (u64, u64) {
            let state = self.state();
            (state.starts, state.resolutions)
        }

        pub(crate) fn pending(&self) -> Option<AttentionAttemptId> {
            self.state()
                .pending
                .as_ref()
                .map(|(attempt, _)| attempt.clone())
        }

        pub(crate) fn epoch(&self) -> Option<u64> {
            self.state().seated.as_ref().map(|(_, epoch)| *epoch)
        }

        pub(crate) fn unseated(&self) -> bool {
            self.state().unseated
        }
    }

    impl AttentionContinuityWitness for KeptWitness {
        fn reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading {
            let mut state = self.state();
            state.calls.push("reading");
            let head = ledger.head();
            let of_this_epoch = matches!(
                &state.seated,
                Some((identity, epoch))
                    if identity == &head.store_identity && *epoch == head.epoch
            );
            if of_this_epoch && !state.unseated {
                if let Some((attempt, starts_after)) = state.pending.clone() {
                    let row = ledger.binding_starts(
                        &attempt.realm_id,
                        &attempt.namespace,
                        &attempt.binding_id,
                    );
                    let recorded = row == Some(attempt.starts);
                    let never_recorded = row.is_none_or(|starts| starts < attempt.starts);
                    if recorded && head.committed_starts == starts_after {
                        // The ledger committed and the witness did not: forward.
                        state.starts = starts_after;
                        state.pending = None;
                    } else if never_recorded && head.committed_starts == state.starts {
                        // The ledger never committed: the binding has no
                        // row, or its row is below this start's count. Back.
                        state.pending = None;
                    }
                }
                if head.committed_resolutions == state.announced {
                    // The ledger holds exactly what was announced: a
                    // resolution it committed and the witness had not
                    // counted yet is counted now.
                    state.resolutions = head.committed_resolutions;
                } else {
                    // An announced resolution the ledger does not hold, or
                    // a ledger that counts more resolutions than this
                    // witness ever announced: every resolution announces
                    // before the ledger writes, so either is a mismatch.
                    state.unseated = true;
                }
                if head.committed_starts != state.starts {
                    // The pending start is settled, or could not be: the
                    // two counts of starts must now be equal. A ledger
                    // ahead of the witness or behind it is a mismatch.
                    state.unseated = true;
                }
                if state.pending.is_some() {
                    // A start the settling left at level counts: the
                    // binding's row holds it and the ledger's count does
                    // not. The witness names the ledger only with no start
                    // pending; the start is kept as the evidence.
                    state.unseated = true;
                }
            }
            state.values(&head)
        }

        fn observed_reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading {
            let state = self.state();
            let head = ledger.head();
            let seated_epoch = match &state.seated {
                Some((identity, epoch)) if !state.unseated && identity == &head.store_identity => {
                    Some(*epoch)
                }
                _ => None,
            };
            if let Some(epoch) = seated_epoch
                && state.announced > state.resolutions
            {
                // Told of a resolution and not counted yet: nothing is
                // named for this moment, and the reading says why, with
                // the witness's own epoch. Whether that is the ledger's
                // epoch is the read's comparison.
                return AttentionContinuityReading {
                    epoch,
                    announcement_outstanding: true,
                    ..AttentionContinuityReading::names_nothing()
                };
            }
            state.values(&head)
        }

        fn start_pending(&self) -> bool {
            self.state().pending.is_some()
        }

        fn intend_start(
            &self,
            attempt: &AttentionAttemptId,
            ledger_starts_after: u64,
        ) -> Result<(), String> {
            let mut state = self.state();
            state.called("intend_start")?;
            if state.pending.is_some() || ledger_starts_after != state.starts + 1 {
                return Err("the intent is out of order".to_string());
            }
            state.pending = Some((attempt.clone(), ledger_starts_after));
            Ok(())
        }

        fn start_committed(
            &self,
            attempt: &AttentionAttemptId,
            ledger_starts_after: u64,
        ) -> Result<(), String> {
            let mut state = self.state();
            state.called("start_committed")?;
            if state.pending == Some((attempt.clone(), ledger_starts_after)) {
                state.starts = ledger_starts_after;
                state.pending = None;
                Ok(())
            } else if state.starts >= ledger_starts_after {
                Ok(())
            } else {
                Err("the commit is not the pending intent's".to_string())
            }
        }

        fn start_not_committed(&self, attempt: &AttentionAttemptId) {
            let mut state = self.state();
            if state.called("start_not_committed").is_err() {
                // The row lost the call.
                return;
            }
            if state
                .pending
                .as_ref()
                .is_some_and(|(pending, _)| pending == attempt)
            {
                state.pending = None;
            }
        }

        fn intend_resolution(&self, ledger_resolutions_after: u64) -> Result<(), String> {
            let mut state = self.state();
            state.called("intend_resolution")?;
            if state.seated.is_some() && !state.unseated {
                state.announced = state.announced.max(ledger_resolutions_after);
            }
            Ok(())
        }

        /// As the file witness: a seated witness counts a committed
        /// resolution within what was announced, changes nothing for one it
        /// counts already, and refuses one above every announcement and
        /// unseats itself, keeping its counts. A witness that is not seated
        /// lets the call pass by.
        fn resolutions_committed(&self, ledger_resolutions_after: u64) -> Result<(), String> {
            let mut state = self.state();
            state.called("resolutions_committed")?;
            if state.seated.is_none() || state.unseated {
                return Ok(());
            }
            if ledger_resolutions_after <= state.resolutions {
                return Ok(());
            }
            if ledger_resolutions_after > state.announced {
                state.unseated = true;
                return Err(format!(
                    "a committed resolution count of {ledger_resolutions_after} was never announced (announced: {})",
                    state.announced
                ));
            }
            state.resolutions = ledger_resolutions_after;
            Ok(())
        }

        fn resolution_not_committed(&self, ledger_resolutions_after: u64) {
            let mut state = self.state();
            if state.called("resolution_not_committed").is_err() {
                // The row lost the call.
                return;
            }
            if state.announced == ledger_resolutions_after {
                state.announced = state
                    .resolutions
                    .max(ledger_resolutions_after.saturating_sub(1));
            }
        }

        fn enroll(&self, store_identity: &str) -> Result<(), String> {
            let mut state = self.state();
            state.called("enroll")?;
            let cut_creation = match &state.seated {
                None => true,
                Some((_, epoch)) => {
                    *epoch == 1
                        && state.starts == 0
                        && state.resolutions == 0
                        && state.announced == 0
                        && state.pending.is_none()
                        && !state.unseated
                }
            };
            if !cut_creation {
                return Err("a witness of an established ledger is here".to_string());
            }
            state.seated = Some((store_identity.to_string(), 1));
            Ok(())
        }

        fn reseat(&self, head: &AttentionLedgerHeadFacts) -> Result<(), String> {
            let mut state = self.state();
            state.called("reseat")?;
            state.seat_on(head);
            Ok(())
        }
    }

    /// One pursued item, its binding and the store both live in, with the
    /// store's ledger in place before the goal is created. The rows set the
    /// clock by calling the store's state with the reading they choose.
    struct Scene {
        store: Arc<MemoryWorkGraphStore>,
        /// The witness the store holds, seated on its ledger.
        witness: Arc<KeptWitness>,
        service: WorkGraphService,
        item: WorkItem,
        binding: WorkAttentionBinding,
        /// The binding's target, as the owner of a claim.
        target: WorkOwner,
    }

    impl Scene {
        async fn new(title: &str) -> Self {
            let store = Arc::new(MemoryWorkGraphStore::new());
            let witness = Arc::new(KeptWitness::default());
            store
                .hold_attention_continuity_witness(witness.clone())
                .await;
            assert_eq!(
                store.ensure_attention_weighing_ledger().await,
                AttentionLedgerCreation::CreatedEnrolled
            );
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
                    finish_by: None,
                    external_refs: Vec::new(),
                    evidence_refs: Vec::new(),
                    status: None,
                    realm_id: None,
                    namespace: None,
                    title: title.to_string(),
                    description: None,
                    target: GoalAttentionTarget::Session {
                        session_id: meerkat_core::SessionId::new(),
                    },
                    mode: WorkAttentionMode::Pursue,
                    completion_policy: WorkCompletionPolicy::SelfAttest,
                    delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                    projection_policy: AttentionProjectionPolicy::default(),
                })
                .await
                .expect("create goal");
            let target = WorkOwner::new(goal.attention.target.owner_key().expect("target key"));
            let mut scene = Self {
                store,
                witness,
                service,
                item: goal.item,
                binding: goal.attention,
                target,
            };
            // The binding's first record is baselined at the revision the
            // item was created at. One write moves the item past it, so a
            // mark finds a revision to reopen.
            scene.move_item().await;
            scene
        }

        fn binding_revision(&self) -> u64 {
            self.binding.machine_state.revision
        }

        fn offer(
            &self,
            projected_item_revision: u64,
            offered_starts: u64,
        ) -> AttentionTurnStartOffer {
            AttentionTurnStartOffer {
                expected_binding_revision: self.binding_revision(),
                projected_item_revision,
                offered_starts,
                turn_starts_enabled: true,
                handover_target: TARGET.to_string(),
            }
        }

        /// Claim the item under `owner`, with a lease of `lease_seconds`.
        async fn claim(&mut self, owner: WorkOwner, lease_seconds: Option<u64>) {
            self.item = self
                .service
                .claim(ClaimWorkItemRequest {
                    id: self.item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: self.item.revision,
                    owner,
                    lease_seconds,
                    lease_expires_at: None,
                })
                .await
                .expect("claim");
        }

        async fn release(&mut self) {
            self.item = self
                .service
                .release(ReleaseWorkItemRequest {
                    id: self.item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: self.item.revision,
                })
                .await
                .expect("release");
        }

        /// A write that raises the item's revision and keeps its claim.
        async fn move_item(&mut self) {
            let before = self.item.revision;
            self.item = self
                .service
                .update(UpdateWorkItemRequest {
                    id: self.item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: self.item.revision,
                    title: Some(format!("{} (moved)", self.item.title)),
                    description: None,
                    priority: None,
                    completion_policy: None,
                    labels: None,
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    finish_by: None,
                    external_refs: Vec::new(),
                })
                .await
                .expect("update");
            assert!(self.item.revision > before, "the write raises the revision");
        }

        fn claimed_at(&self) -> DateTime<Utc> {
            self.item.claim.as_ref().expect("claim").claimed_at
        }

        async fn mark_at(&self, now: DateTime<Utc>) -> AttentionWeighing {
            self.try_mark_at(now).await.expect("mark")
        }

        /// The store's mark, with its refusal kept.
        async fn try_mark_at(
            &self,
            now: DateTime<Utc>,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.store.inner.write().await.mark_attention_unweighed(
                &self.item.realm_id,
                &self.item.namespace,
                &self.binding.binding_id,
                self.binding_revision(),
                anothers_write(),
                now,
            )
        }

        /// The mark input sent straight to the machine through the module's
        /// seam, nothing stored: what the machine itself answers for the
        /// stored record and the stored item at `now`.
        async fn mark_directly(
            &self,
            now: DateTime<Utc>,
        ) -> Result<AttentionWeighing, WeighingRefusal> {
            let state = self.store.inner.read().await;
            let reading = state
                .weighing_reading(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                    now,
                )
                .expect("reading");
            let scene = &reading.scene;
            super::apply_weighing(
                &scene.binding,
                scene.weighing,
                super::mark_input(
                    scene,
                    scene.binding.machine_state.revision,
                    &anothers_write(),
                ),
            )
            .map(|(marked, _)| marked)
        }

        async fn decide_at(
            &self,
            projected_item_revision: u64,
            offered_starts: u64,
            now: DateTime<Utc>,
        ) -> AttentionTurnStartDecision {
            self.store
                .inner
                .write()
                .await
                .decide_attention_turn_start(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                    self.offer(projected_item_revision, offered_starts),
                    now,
                )
                .expect("decision")
        }

        /// The completion of a turn that wrote nothing.
        async fn complete(
            &self,
            item_revision: u64,
            offered_starts: u64,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.complete_through(item_revision, offered_starts, item_revision)
                .await
        }

        async fn complete_through(
            &self,
            item_revision: u64,
            offered_starts: u64,
            weighed_through_item_revision: u64,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.store
                .complete_attention_turn(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                    item_revision,
                    offered_starts,
                    weighed_through_item_revision,
                )
                .await
        }

        async fn weighing(&self) -> AttentionWeighing {
            self.store
                .attention_weighing(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                )
                .await
                .expect("a record")
        }

        /// Take the binding's record out of the ledger: a binding with no
        /// record, as one older than the ledger is.
        async fn remove_record(&self) {
            let key = super::attention_key(
                &self.item.realm_id,
                &self.item.namespace,
                &self.binding.binding_id,
            );
            self.store
                .inner
                .write()
                .await
                .attention_weighing
                .remove(&key);
        }

        /// The start input sent straight to the machine through the module's
        /// seam, with no verdict asked first and nothing stored: what the
        /// machine itself answers for the stored record, the stored item and
        /// the claim and continuity observations a decision would read at
        /// `now`.
        async fn start_directly(
            &self,
            projected_item_revision: u64,
            offered_starts: u64,
            now: DateTime<Utc>,
        ) -> Result<AttentionWeighing, WeighingRefusal> {
            let state = self.store.inner.read().await;
            let reading = state
                .weighing_reading(
                    &self.item.realm_id,
                    &self.item.namespace,
                    &self.binding.binding_id,
                    now,
                )
                .expect("reading");
            let scene = &reading
                .scene
                .with_continuity(state.observe_continuity())
                .expect("the continuity's answer");
            super::apply_weighing(
                &scene.binding,
                scene.weighing,
                super::start_input(
                    scene,
                    &AttentionTurnStartOffer {
                        expected_binding_revision: scene.binding.machine_state.revision,
                        projected_item_revision,
                        offered_starts,
                        turn_starts_enabled: true,
                        handover_target: TARGET.to_string(),
                    },
                ),
            )
            .map(|(started, _)| started)
        }

        /// The decision wrote nothing but the record: the stored binding and
        /// the stored item are what the row last saw.
        async fn assert_binding_and_item_untouched(&self) {
            let binding = self
                .service
                .attention_binding(AttentionBindingRequest {
                    binding_id: self.binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("binding")
                .attention;
            assert_eq!(binding, self.binding);
            let item = self
                .service
                .get(None, None, self.item.id.clone())
                .await
                .expect("item");
            assert_eq!(item, self.item);
        }
    }

    fn millis(at: DateTime<Utc>) -> u64 {
        u64::try_from(at.timestamp_millis()).expect("after the epoch")
    }

    /// The store answered with the machine's refusal of the input.
    fn machine_refused_through_the_store(error: &AttentionLedgerError) -> bool {
        matches!(error, AttentionLedgerError::Refused { .. })
    }

    fn assert_refused(decision: &AttentionTurnStartDecision) {
        assert!(
            matches!(
                decision,
                AttentionTurnStartDecision::Refused {
                    refusal: WeighingRefusal::GuardRejected { .. }
                }
            ),
            "expected the machine's guard refusal, got {decision:?}"
        );
    }

    /// The machine refused an input sent straight to it, on a guard.
    fn assert_machine_refused(case: &str, answer: &Result<AttentionWeighing, WeighingRefusal>) {
        assert!(
            matches!(answer, Err(WeighingRefusal::GuardRejected { .. })),
            "{case}: expected the machine's guard refusal, got {answer:?}"
        );
    }

    /// The machine accepted a start sent straight to it: started at
    /// `revision` with the count at `starts`.
    fn assert_start_accepted(
        case: &str,
        answer: &Result<AttentionWeighing, WeighingRefusal>,
        revision: u64,
        starts: u64,
    ) {
        assert!(
            answer.is_ok(),
            "{case}: expected the start to be accepted, got {answer:?}"
        );
        let started = answer.as_ref().expect("accepted");
        assert_eq!(
            started.record,
            attention_dsl::AttentionWeighingRecord::Started,
            "{case}"
        );
        assert_eq!(started.weighed_item_revision, revision, "{case}");
        assert_eq!(started.starts, starts, "{case}");
    }

    /// MISSING RECORD. A binding whose record is missing: whatever a caller
    /// marks, nothing becomes owed and nothing starts. A record comes into
    /// being with its binding and from the store alone, so a record that is
    /// not there stays not there.
    #[tokio::test]
    async fn attention_start_is_refused_from_a_missing_record_whatever_a_caller_marks() {
        let scene = Scene::new("missing record").await;
        let key = super::attention_key(
            &scene.item.realm_id,
            &scene.item.namespace,
            &scene.binding.binding_id,
        );
        scene
            .store
            .inner
            .write()
            .await
            .attention_weighing
            .remove(&key);
        let now = Utc::now();

        let marked = scene.try_mark_at(now).await;
        assert!(
            marked.is_err(),
            "a mark on a missing record must be refused, got {marked:?}"
        );
        let decision = scene.decide_at(scene.item.revision, 0, now).await;

        assert_eq!(decision, AttentionTurnStartDecision::NoRecord);
        assert!(
            !scene
                .store
                .inner
                .read()
                .await
                .attention_weighing
                .contains_key(&key),
            "nothing wrote a record"
        );
        scene.assert_binding_and_item_untouched().await;
    }

    /// POSITIVE. A record marked unweighed and a live claim in the binding's
    /// target key: the start commits, bound to that claim, under count 1.
    #[tokio::test]
    async fn attention_turn_start_commits_under_a_live_claim_in_the_targets_key() {
        let mut scene = Scene::new("live claim").await;
        let marked = scene.mark_at(Utc::now()).await;
        assert_eq!(
            marked,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::NeverWeighed,
                ..Default::default()
            }
        );
        scene.claim(scene.target.clone(), Some(3600)).await;
        let now = scene.claimed_at() + Duration::seconds(1);

        let decision = scene.decide_at(scene.item.revision, 0, now).await;

        assert_eq!(decision, AttentionTurnStartDecision::Started { starts: 1 });
        assert_eq!(
            scene.weighing().await,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Started,
                weighed_item_revision: scene.item.revision,
                bound_claimed_at_utc_ms: millis(scene.claimed_at()),
                starts: 1,
                started_claimed_at_utc_ms: millis(scene.claimed_at()),
                incomplete_end_starts: 0,
                marked_item_revision: 0,
                ..Default::default()
            }
        );
        scene.assert_binding_and_item_untouched().await;
    }

    /// EXPIRED. The record is bound to a leased claim; the clock reaches the
    /// lease end with no write. The claim is lost and nothing starts.
    #[tokio::test]
    async fn attention_turn_start_is_refused_when_the_claims_lease_has_lapsed() {
        let mut scene = Scene::new("lapsed lease").await;
        scene.claim(scene.target.clone(), Some(3600)).await;
        let marked = scene.mark_at(scene.claimed_at()).await;
        assert_eq!(marked.bound_claimed_at_utc_ms, millis(scene.claimed_at()));
        let lease_end = scene
            .item
            .claim
            .as_ref()
            .expect("claim")
            .lease_expires_at
            .expect("lease end");

        // At the lease end itself the lease has lapsed, as the item's own
        // lapse test has it.
        for now in [lease_end, lease_end + Duration::hours(1)] {
            let decision = scene.decide_at(scene.item.revision, 0, now).await;
            assert_eq!(decision, AttentionTurnStartDecision::ClaimLost);
            assert_eq!(scene.weighing().await, marked);
        }
        // Nobody observed the lapse: the item still carries the claim.
        scene.assert_binding_and_item_untouched().await;
        assert!(scene.item.claim.is_some());
    }

    /// NONE and REASSIGNED. The bound record's claim is released, then the
    /// item is claimed under another owner key: lost both times. Then the
    /// binding itself is superseded: not active.
    #[tokio::test]
    async fn attention_turn_start_is_refused_when_the_claim_is_held_under_another_key() {
        let mut scene = Scene::new("another key").await;
        scene.claim(scene.target.clone(), None).await;
        let marked = scene.mark_at(scene.claimed_at()).await;
        assert_eq!(marked.bound_claimed_at_utc_ms, millis(scene.claimed_at()));

        scene.release().await;
        assert!(scene.item.claim.is_none());
        let decision = scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        assert_eq!(decision, AttentionTurnStartDecision::ClaimLost);
        assert_eq!(scene.weighing().await, marked);

        let another = WorkOwner::new(WorkOwnerKey::agent("another").expect("owner key"));
        scene.claim(another, None).await;
        let decision = scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        assert_eq!(decision, AttentionTurnStartDecision::ClaimLost);
        assert_eq!(scene.weighing().await, marked);
        scene.assert_binding_and_item_untouched().await;

        let reassigned = scene
            .service
            .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                binding_id: scene.binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: scene.binding_revision(),
                target: GoalAttentionTarget::Session {
                    session_id: meerkat_core::SessionId::new(),
                },
                principal: "operator".to_string(),
                reason: "the row supersedes the binding".to_string(),
            })
            .await
            .expect("reassign");
        scene.binding = reassigned.previous;
        let decision = scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        assert_eq!(decision, AttentionTurnStartDecision::NotActive);
        assert_eq!(scene.weighing().await, marked);
    }

    /// TWICE-OFFERED. Two decisions under one count start one turn. After the
    /// item moves a start is still outstanding: neither the passed count nor
    /// the current one starts a second turn, and a mark does not reopen it:
    /// it keeps the record started and stores the revision of another's
    /// write, once per revision.
    #[tokio::test]
    async fn attention_turn_start_offered_twice_under_one_count_starts_once() {
        let mut scene = Scene::new("twice offered").await;
        scene.claim(scene.target.clone(), Some(3600)).await;
        scene.mark_at(scene.claimed_at()).await;
        let now = scene.claimed_at() + Duration::seconds(1);

        let first = scene.decide_at(scene.item.revision, 0, now).await;
        assert_eq!(first, AttentionTurnStartDecision::Started { starts: 1 });
        let started = scene.weighing().await;
        let second = scene.decide_at(scene.item.revision, 0, now).await;
        assert_eq!(second, AttentionTurnStartDecision::AlreadyStarted);
        assert_eq!(scene.weighing().await, started);

        scene.move_item().await;
        for offered in [0, 1] {
            let decision = scene.decide_at(scene.item.revision, offered, now).await;
            assert_eq!(decision, AttentionTurnStartDecision::AlreadyStarted);
            assert_eq!(scene.weighing().await, started);
        }

        // A mark on a started record keeps it started: it stores the
        // revision of another's write and reopens nothing.
        let marked = scene
            .try_mark_at(now)
            .await
            .expect("the mark of another's write while a start is outstanding");
        assert_eq!(
            marked,
            AttentionWeighing {
                marked_item_revision: scene.item.revision,
                ..started
            }
        );
        assert_eq!(
            memory_row(&scene, &scene.binding).await.marked_by,
            Some(another_member()),
            "the memory store's row names the member that wrote"
        );
        for offered in [0, 1] {
            let decision = scene.decide_at(scene.item.revision, offered, now).await;
            assert_eq!(decision, AttentionTurnStartDecision::AlreadyStarted);
            assert_eq!(scene.weighing().await, marked);
        }
        let again = scene.try_mark_at(now).await;
        assert!(
            again.as_ref().is_err_and(machine_refused_through_the_store),
            "expected a second mark at the same revision to be refused, got {again:?}"
        );
        assert_eq!(scene.weighing().await, marked);
    }

    /// An unclaimed pursued item stands as it is: the start commits and the
    /// record stays unbound.
    #[tokio::test]
    async fn attention_turn_start_of_an_unclaimed_item_stands_unbound() {
        let scene = Scene::new("unclaimed").await;
        // Through the store itself, which reads its own clock under its lock.
        scene
            .store
            .mark_attention_unweighed(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                scene.binding_revision(),
                anothers_write(),
            )
            .await
            .expect("mark");

        let decision = scene
            .store
            .decide_attention_turn_start(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                scene.offer(scene.item.revision, 0),
            )
            .await
            .expect("decision");

        assert_eq!(decision, AttentionTurnStartDecision::Started { starts: 1 });
        assert_eq!(
            scene.weighing().await,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Started,
                weighed_item_revision: scene.item.revision,
                bound_claimed_at_utc_ms: 0,
                starts: 1,
                started_claimed_at_utc_ms: 0,
                incomplete_end_starts: 0,
                marked_item_revision: 0,
                ..Default::default()
            }
        );
        scene.assert_binding_and_item_untouched().await;
    }

    /// A start weighs the item's current revision only, and a completion
    /// counts only for the revision its turn was started at.
    #[tokio::test]
    async fn attention_turn_start_weighs_only_the_current_revision() {
        // The completion first, then a newer revision.
        let mut scene = Scene::new("completion first").await;
        scene.mark_at(Utc::now()).await;
        scene.move_item().await;
        let behind = scene
            .decide_at(scene.item.revision - 1, 0, Utc::now())
            .await;
        assert_refused(&behind);
        let first_revision = scene.item.revision;
        let first = scene.decide_at(first_revision, 0, Utc::now()).await;
        assert_eq!(first, AttentionTurnStartDecision::Started { starts: 1 });
        let weighed = scene.complete(first_revision, 0).await.expect("completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Weighed,
                weighed_item_revision: first_revision,
                bound_claimed_at_utc_ms: 0,
                starts: 1,
                started_claimed_at_utc_ms: 0,
                incomplete_end_starts: 0,
                marked_item_revision: 0,
                ..Default::default()
            }
        );
        let settled = scene.decide_at(first_revision, 1, Utc::now()).await;
        assert_eq!(settled, AttentionTurnStartDecision::UpToDate);
        scene.move_item().await;
        // Owed again with the count at 1: an offer under the passed count
        // starts nothing, the offer under the current count starts.
        let passed = scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        assert_refused(&passed);
        assert_eq!(scene.weighing().await, weighed);
        let second = scene.decide_at(scene.item.revision, 1, Utc::now()).await;
        assert_eq!(second, AttentionTurnStartDecision::Started { starts: 2 });

        // A write during the turn: a start is outstanding, so the newer
        // revision starts nothing until the turn's own completion.
        let mut scene = Scene::new("write during the turn").await;
        scene.mark_at(Utc::now()).await;
        let first_revision = scene.item.revision;
        let first = scene.decide_at(first_revision, 0, Utc::now()).await;
        assert_eq!(first, AttentionTurnStartDecision::Started { starts: 1 });
        let started = scene.weighing().await;
        scene.move_item().await;
        let second_revision = scene.item.revision;
        let during = scene.decide_at(second_revision, 1, Utc::now()).await;
        assert_eq!(during, AttentionTurnStartDecision::AlreadyStarted);
        assert_eq!(scene.weighing().await, started);

        // A completion that names the newer revision is refused: the record
        // was started at the older one. It writes nothing.
        let stale = scene.complete(second_revision, 0).await;
        assert!(
            stale.as_ref().is_err_and(machine_refused_through_the_store),
            "expected a refusal, got {stale:?}"
        );
        assert_eq!(scene.weighing().await, started);

        // The turn's own completion, then the one start that weighs whatever
        // was written meanwhile.
        let weighed = scene.complete(first_revision, 0).await.expect("completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Weighed,
                ..started
            }
        );
        let after = scene.decide_at(second_revision, 1, Utc::now()).await;
        assert_eq!(after, AttentionTurnStartDecision::Started { starts: 2 });
        assert_eq!(
            scene.weighing().await,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Started,
                weighed_item_revision: second_revision,
                starts: 2,
                ..started
            }
        );
    }

    /// DIRECT. The start input sent straight to the machine, with no verdict
    /// asked first: every refusal of a start is the machine's own, whatever a
    /// caller asked before it. A refusal does not name its guard, so each
    /// refused input but the first two has a twin that differs in the one
    /// value named and is accepted. These inputs store nothing.
    #[tokio::test]
    async fn attention_turn_start_is_refused_by_the_machine_whatever_the_caller_asked_first() {
        // a. A record started at the item's revision, the current count: the
        // same-revision second start.
        let scene = Scene::new("started at the item's revision").await;
        scene.mark_at(Utc::now()).await;
        let revision = scene.item.revision;
        scene.decide_at(revision, 0, Utc::now()).await;
        let again = scene.start_directly(revision, 1, Utc::now()).await;
        assert_machine_refused("a. started, the same revision, the current count", &again);
        let started = scene.weighing().await;
        assert_eq!(
            started,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Started,
                weighed_item_revision: revision,
                bound_claimed_at_utc_ms: 0,
                starts: 1,
                started_claimed_at_utc_ms: 0,
                incomplete_end_starts: 0,
                marked_item_revision: 0,
                ..Default::default()
            }
        );

        // b. A record started, the item moved since, the current count: a
        // start for a newer revision while one is outstanding.
        let mut scene = Scene::new("started and behind").await;
        scene.mark_at(Utc::now()).await;
        scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        scene.move_item().await;
        let behind = scene
            .start_directly(scene.item.revision, 1, Utc::now())
            .await;
        assert_machine_refused("b. started, the item moved, the current count", &behind);

        // c. An owed record and a projection one revision behind the item.
        // Twin: the item's own revision as the projection.
        let mut scene = Scene::new("stale projection").await;
        scene.mark_at(Utc::now()).await;
        scene.move_item().await;
        let revision = scene.item.revision;
        let stale = scene.start_directly(revision - 1, 0, Utc::now()).await;
        assert_machine_refused("c. owed, a projection one revision behind", &stale);
        let current = scene.start_directly(revision, 0, Utc::now()).await;
        assert_start_accepted("c. its twin, the item's revision", &current, revision, 1);

        // d. A record owed again after its completion, the count at 1, offered
        // the passed count 0. Twin: offered 1.
        let mut scene = Scene::new("passed count").await;
        scene.mark_at(Utc::now()).await;
        let first_revision = scene.item.revision;
        scene.decide_at(first_revision, 0, Utc::now()).await;
        scene.complete(first_revision, 0).await.expect("completion");
        scene.move_item().await;
        let revision = scene.item.revision;
        let passed = scene.start_directly(revision, 0, Utc::now()).await;
        assert_machine_refused("d. owed, the count at 1, offered 0", &passed);
        let offered = scene.start_directly(revision, 1, Utc::now()).await;
        assert_start_accepted("d. its twin, offered 1", &offered, revision, 2);

        // e. A record bound to a leased claim, read at the lease's end. Twin:
        // the same input read while the lease runs.
        let mut scene = Scene::new("lapsed lease, directly").await;
        scene.claim(scene.target.clone(), Some(3600)).await;
        scene.mark_at(scene.claimed_at()).await;
        let revision = scene.item.revision;
        let lease_end = scene
            .item
            .claim
            .as_ref()
            .expect("claim")
            .lease_expires_at
            .expect("lease end");
        let lapsed = scene.start_directly(revision, 0, lease_end).await;
        assert_machine_refused("e. bound, the lease lapsed", &lapsed);
        let live = scene
            .start_directly(revision, 0, scene.claimed_at() + Duration::seconds(1))
            .await;
        assert_start_accepted("e. its twin, the lease running", &live, revision, 1);

        // f. A binding that is not Active (superseded). Twin: the same record
        // on the binding while it is Active. A phase with no start arm at all
        // may answer that no transition matches; either way the machine
        // refuses.
        let mut scene = Scene::new("not active, directly").await;
        scene.mark_at(Utc::now()).await;
        let active = scene
            .start_directly(scene.item.revision, 0, Utc::now())
            .await;
        assert_start_accepted(
            "f. its twin, the Active binding",
            &active,
            scene.item.revision,
            1,
        );
        let reassigned = scene
            .service
            .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                binding_id: scene.binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: scene.binding_revision(),
                target: GoalAttentionTarget::Session {
                    session_id: meerkat_core::SessionId::new(),
                },
                principal: "operator".to_string(),
                reason: "the row supersedes the binding".to_string(),
            })
            .await
            .expect("reassign");
        scene.binding = reassigned.previous;
        scene.item = scene
            .service
            .get(None, None, scene.item.id.clone())
            .await
            .expect("item");
        let superseded = scene
            .start_directly(scene.item.revision, 0, Utc::now())
            .await;
        assert!(
            matches!(
                superseded,
                Err(WeighingRefusal::GuardRejected { .. }
                    | WeighingRefusal::NoMatchingTransition { .. })
            ),
            "f. a binding that is not Active: expected the machine's refusal, got {superseded:?}"
        );

        // g. A binding whose record is missing. Twin: the same input while
        // the record is there (baselined behind the item, so a turn is
        // owed).
        let scene = Scene::new("no record, directly").await;
        let revision = scene.item.revision;
        let recorded = scene.start_directly(revision, 0, Utc::now()).await;
        assert_start_accepted("g. its twin, the record in place", &recorded, revision, 1);
        scene.remove_record().await;
        let unrecorded = scene.start_directly(revision, 0, Utc::now()).await;
        assert_machine_refused("g. no record", &unrecorded);

        // h. A record weighed at the item's current revision: up to date,
        // nothing is owed. Twin: the item moves, and the item's revision and
        // the projection move together with it.
        let mut scene = Scene::new("up to date, directly").await;
        scene.mark_at(Utc::now()).await;
        let first_revision = scene.item.revision;
        scene.decide_at(first_revision, 0, Utc::now()).await;
        scene.complete(first_revision, 0).await.expect("completion");
        let settled = scene.start_directly(first_revision, 1, Utc::now()).await;
        assert_machine_refused("h. weighed at the item's revision", &settled);
        scene.move_item().await;
        let moved = scene
            .start_directly(scene.item.revision, 1, Utc::now())
            .await;
        assert_start_accepted(
            "h. its twin, after the item moved",
            &moved,
            scene.item.revision,
            2,
        );
    }

    /// DIRECT, THE MARK. The mark input sent straight to the machine: it
    /// reopens nothing and brings nothing into being. A started record, a
    /// record weighed at the item's unchanged revision and a missing record
    /// are refused; once the item has moved past the record the same mark is
    /// accepted.
    #[tokio::test]
    async fn attention_mark_is_refused_by_the_machine_on_a_started_or_up_to_date_record() {
        // m4. A record baselined behind the item: the mark is accepted.
        let mut scene = Scene::new("the mark, directly").await;
        let fresh = scene.mark_directly(Utc::now()).await;
        assert!(
            matches!(
                fresh,
                Ok(AttentionWeighing {
                    record: attention_dsl::AttentionWeighingRecord::NeverWeighed,
                    weighed_item_revision: 0,
                    starts: 0,
                    ..
                })
            ),
            "m4. baselined behind the item: expected the mark to be accepted, got {fresh:?}"
        );
        scene.mark_at(Utc::now()).await;

        // m1. A started record whose item has not moved since the start: the
        // mark is refused and the record stays.
        let revision = scene.item.revision;
        scene.decide_at(revision, 0, Utc::now()).await;
        let started = scene.weighing().await;
        assert_eq!(
            started.record,
            attention_dsl::AttentionWeighingRecord::Started
        );
        let on_started = scene.mark_directly(Utc::now()).await;
        assert_machine_refused("m1. a mark on a started record", &on_started);
        assert_eq!(scene.weighing().await, started);

        // m2. A record weighed at the item's unchanged revision: refused,
        // straight to the machine and through the store.
        let weighed = scene.complete(revision, 0).await.expect("completion");
        let unchanged = scene.mark_directly(Utc::now()).await;
        assert_machine_refused("m2. a mark at an unchanged revision", &unchanged);
        let through_the_store = scene.try_mark_at(Utc::now()).await;
        assert!(
            through_the_store
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "m2. expected the store's mark to be refused, got {through_the_store:?}"
        );
        assert_eq!(scene.weighing().await, weighed);

        // m3. Its twin: the item moves, and the same mark is accepted. The
        // count is kept, and one start at the new revision then starts.
        scene.move_item().await;
        let moved = scene.mark_directly(Utc::now()).await;
        assert!(
            matches!(
                moved,
                Ok(AttentionWeighing {
                    record: attention_dsl::AttentionWeighingRecord::NeverWeighed,
                    weighed_item_revision: 0,
                    starts: 1,
                    ..
                })
            ),
            "m3. after the item moved: expected the mark to be accepted, got {moved:?}"
        );
        let marked = scene.mark_at(Utc::now()).await;
        assert_eq!(
            marked,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::NeverWeighed,
                weighed_item_revision: 0,
                bound_claimed_at_utc_ms: 0,
                starts: 1,
                started_claimed_at_utc_ms: 0,
                incomplete_end_starts: 0,
                marked_item_revision: 0,
                ..Default::default()
            }
        );
        let next = scene.decide_at(scene.item.revision, 1, Utc::now()).await;
        assert_eq!(next, AttentionTurnStartDecision::Started { starts: 2 });

        // m5. No record: the mark brings nothing into being.
        let scene = Scene::new("the mark on no record, directly").await;
        scene.remove_record().await;
        let missing = scene.mark_directly(Utc::now()).await;
        assert_machine_refused("m5. a mark on no record", &missing);
    }

    // --- the ledger: the first record, the closed default, a reopen ---

    fn session_target() -> GoalAttentionTarget {
        GoalAttentionTarget::Session {
            session_id: meerkat_core::SessionId::new(),
        }
    }

    fn goal_request(
        title: &str,
        mode: WorkAttentionMode,
        target: GoalAttentionTarget,
    ) -> GoalCreateRequest {
        GoalCreateRequest {
            failed_child_join_policy: Default::default(),
            cancelled_child_join_policy: Default::default(),
            priority: Default::default(),
            labels: Default::default(),
            due_at: None,
            not_before: None,
            snoozed_until: None,
            finish_by: None,
            external_refs: Vec::new(),
            evidence_refs: Vec::new(),
            status: None,
            realm_id: None,
            namespace: None,
            title: title.to_string(),
            description: None,
            target,
            mode,
            completion_policy: WorkCompletionPolicy::SelfAttest,
            delegated_authority: match mode {
                WorkAttentionMode::Coordinate => AttentionDelegatedAuthority::AddEvidence,
                _ => AttentionDelegatedAuthority::CloseIfPolicyAllows,
            },
            projection_policy: AttentionProjectionPolicy::default(),
        }
    }

    fn baselined_at(revision: u64) -> AttentionWeighing {
        AttentionWeighing {
            record: attention_dsl::AttentionWeighingRecord::Baselined,
            weighed_item_revision: revision,
            ..Default::default()
        }
    }

    fn unresolved() -> AttentionWeighing {
        AttentionWeighing {
            record: attention_dsl::AttentionWeighingRecord::Unresolved,
            ..Default::default()
        }
    }

    /// One ledger row as the file stores it: binding, item, target, epoch,
    /// row revision, record.
    type StoredLedgerRow = (String, String, String, i64, i64, String);

    /// A WorkGraph file in a temporary directory and the durable store over
    /// it. Every row writes only there.
    struct Durable {
        dir: tempfile::TempDir,
        store: Arc<SqliteWorkGraphStore>,
        service: WorkGraphService,
        /// The witness every store object over this file holds, enrolled by
        /// the ledger's creation. It lives outside the file's directory and
        /// across `reopen`.
        witness: Arc<KeptWitness>,
    }

    impl Durable {
        fn path(dir: &tempfile::TempDir) -> std::path::PathBuf {
            dir.path().join("workgraph.sqlite")
        }

        /// A new file. With `home` the ledger is created before anything is
        /// written to the file.
        fn new(home: bool) -> Self {
            let scene = Self::over(
                tempfile::tempdir().expect("temporary directory"),
                Arc::new(KeptWitness::default()),
            );
            if home {
                scene
                    .store
                    .ensure_attention_weighing_ledger()
                    .expect("the ledger");
            }
            scene
        }

        fn over(dir: tempfile::TempDir, witness: Arc<KeptWitness>) -> Self {
            let store = Arc::new(SqliteWorkGraphStore::open(Self::path(&dir)).expect("open"));
            store
                .hold_attention_continuity_witness(witness.clone())
                .expect("the store takes its witness");
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            Self {
                dir,
                store,
                service,
                witness,
            }
        }

        /// A new store object over the same file: what a restart reads.
        fn reopen(self) -> Self {
            let Self {
                dir,
                store,
                service,
                witness,
            } = self;
            drop(service);
            drop(store);
            Self::over(dir, witness)
        }

        /// A plain connection to the file, for what no store method does.
        fn raw(&self) -> rusqlite::Connection {
            rusqlite::Connection::open(Self::path(&self.dir)).expect("a plain connection")
        }

        async fn goal_for(
            &self,
            title: &str,
            mode: WorkAttentionMode,
            target: GoalAttentionTarget,
        ) -> (WorkItem, WorkAttentionBinding) {
            let goal = self
                .service
                .create_goal(goal_request(title, mode, target))
                .await
                .expect("create goal");
            (goal.item, goal.attention)
        }

        async fn goal(&self, title: &str) -> (WorkItem, WorkAttentionBinding) {
            self.goal_for(title, WorkAttentionMode::Pursue, session_target())
                .await
        }

        async fn item(&self, item: &WorkItem) -> WorkItem {
            self.service
                .get(None, None, item.id.clone())
                .await
                .expect("item")
        }

        /// A write that raises the item's revision.
        async fn move_item(&self, item: &WorkItem) -> WorkItem {
            let current = self.item(item).await;
            self.service
                .update(UpdateWorkItemRequest {
                    id: current.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: current.revision,
                    title: Some(format!("{} (moved)", current.title)),
                    description: None,
                    priority: None,
                    completion_policy: None,
                    labels: None,
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    finish_by: None,
                    external_refs: Vec::new(),
                })
                .await
                .expect("update")
        }

        async fn claim(&self, item: &WorkItem, owner: WorkOwner) -> WorkItem {
            self.service
                .claim(ClaimWorkItemRequest {
                    id: item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    owner,
                    lease_seconds: Some(3600),
                    lease_expires_at: None,
                })
                .await
                .expect("claim")
        }

        async fn release(&self, item: &WorkItem) -> WorkItem {
            self.service
                .release(ReleaseWorkItemRequest {
                    id: item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                })
                .await
                .expect("release")
        }

        /// Bind the item once more, to `target`.
        async fn bind(&self, item: &WorkItem, target: GoalAttentionTarget) -> WorkAttentionBinding {
            let current = self.item(item).await;
            self.service
                .bind_goal_attention(GoalBindExistingRequest {
                    item_id: current.id.clone(),
                    expected_item_revision: current.revision,
                    realm_id: None,
                    namespace: None,
                    target,
                    mode: WorkAttentionMode::Pursue,
                    delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                    projection_policy: AttentionProjectionPolicy::default(),
                })
                .await
                .expect("bind")
                .attention
        }

        /// The break-glass reassign: the replaced binding and its
        /// replacement.
        async fn reassign(
            &self,
            binding: &WorkAttentionBinding,
            target: GoalAttentionTarget,
        ) -> (WorkAttentionBinding, WorkAttentionBinding) {
            let reassigned = self
                .service
                .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: binding.machine_state.revision,
                    target,
                    principal: "operator".to_string(),
                    reason: "the row replaces the binding".to_string(),
                })
                .await
                .expect("reassign");
            (reassigned.previous, reassigned.attention)
        }

        fn row(&self, binding: &WorkAttentionBinding) -> Option<AttentionLedgerRow> {
            self.store
                .attention_ledger_row(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                )
                .expect("the ledger's read")
        }

        /// The pursuit's mark of a write that was another's.
        fn mark(
            &self,
            binding: &WorkAttentionBinding,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.mark_written_by(binding, anothers_write())
        }

        /// A mark that does not say who wrote.
        fn mark_unattributed(
            &self,
            binding: &WorkAttentionBinding,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.mark_written_by(binding, AttentionWriteAttribution::NotStated)
        }

        fn mark_written_by(
            &self,
            binding: &WorkAttentionBinding,
            written_by: AttentionWriteAttribution,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.store.mark_attention_unweighed_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                binding.machine_state.revision,
                written_by,
                Utc::now(),
            )
        }

        fn decide(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
        ) -> AttentionTurnStartDecision {
            self.store
                .decide_attention_turn_start_at(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    AttentionTurnStartOffer {
                        expected_binding_revision: binding.machine_state.revision,
                        projected_item_revision: item.revision,
                        offered_starts,
                        turn_starts_enabled: true,
                        handover_target: TARGET.to_string(),
                    },
                    Utc::now(),
                )
                .expect("decision")
        }

        /// The completion of a turn that wrote nothing.
        fn complete(
            &self,
            binding: &WorkAttentionBinding,
            item_revision: u64,
            offered_starts: u64,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.complete_through(binding, item_revision, offered_starts, item_revision)
        }

        fn complete_through(
            &self,
            binding: &WorkAttentionBinding,
            item_revision: u64,
            offered_starts: u64,
            weighed_through_item_revision: u64,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.store.complete_attention_turn(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                item_revision,
                offered_starts,
                weighed_through_item_revision,
            )
        }

        /// Bring the binding to "started": the item moves, the record is
        /// marked, and the turn starts under the record's current count.
        /// Returns the item as it stands.
        async fn start_a_turn(&self, binding: &WorkAttentionBinding, item: &WorkItem) -> WorkItem {
            let item = self.move_item(item).await;
            self.mark(binding).expect("mark");
            let offered = self.row(binding).expect("row").weighing.starts;
            assert_eq!(
                self.decide(binding, &item, offered),
                AttentionTurnStartDecision::Started {
                    starts: offered + 1
                }
            );
            item
        }

        /// Every ledger row as it is stored.
        fn ledger_rows(&self) -> Vec<StoredLedgerRow> {
            let conn = self.raw();
            let mut statement = conn
                .prepare(
                    "SELECT binding_id, item_id, target_key, epoch, row_revision, weighing_json
                     FROM workgraph_attention_weighing ORDER BY binding_id",
                )
                .expect("prepare");
            statement
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                })
                .expect("query")
                .collect::<Result<Vec<_>, _>>()
                .expect("rows")
        }

        /// Remove a binding row as a prune does, by its id.
        fn prune(&self, binding: &WorkAttentionBinding) {
            let removed = self
                .raw()
                .execute(
                    "DELETE FROM workgraph_attention WHERE binding_id = ?1",
                    rusqlite::params![binding.binding_id.as_str()],
                )
                .expect("prune");
            assert_eq!(removed, 1);
        }

        fn remove_row(&self, binding: &WorkAttentionBinding) {
            let removed = self
                .raw()
                .execute(
                    "DELETE FROM workgraph_attention_weighing WHERE binding_id = ?1",
                    rusqlite::params![binding.binding_id.as_str()],
                )
                .expect("remove the row");
            assert_eq!(removed, 1);
        }
    }

    /// A binding with no row: no mark, no start, no completion, and nothing
    /// written.
    fn assert_closed_with_no_row(scene: &Durable, binding: &WorkAttentionBinding, item: &WorkItem) {
        assert_eq!(scene.row(binding), None);
        assert!(
            scene
                .mark(binding)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a binding with no row takes no mark"
        );
        assert_eq!(
            scene.decide(binding, item, 0),
            AttentionTurnStartDecision::NoRecord
        );
        assert!(
            scene
                .complete(binding, item.revision, 0)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a binding with no row takes no completion"
        );
        assert_eq!(scene.row(binding), None, "nothing wrote a row");
    }

    /// A row the ledger's evidence does not carry: no mark, no start, no
    /// completion, and nothing written.
    fn assert_untrusted(scene: &Durable, binding: &WorkAttentionBinding, item: &WorkItem) {
        let before = scene.row(binding);
        assert!(before.is_some());
        assert!(
            scene
                .mark(binding)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "an untrusted row takes no mark"
        );
        assert_eq!(
            scene.decide(binding, item, 0),
            AttentionTurnStartDecision::Untrusted
        );
        assert!(
            scene
                .complete(binding, item.revision, 0)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "an untrusted row takes no completion"
        );
        assert_eq!(scene.row(binding), before, "nothing was written");
    }

    /// An unresolved record: no mark, no start, and nothing written.
    fn assert_closed_unresolved(scene: &Durable, binding: &WorkAttentionBinding, item: &WorkItem) {
        let before = scene.row(binding);
        assert_eq!(
            before.as_ref().map(|row| row.weighing),
            Some(unresolved()),
            "the record is unresolved"
        );
        assert!(
            scene
                .mark(binding)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "an unresolved record takes no mark"
        );
        assert_eq!(
            scene.decide(binding, item, 0),
            AttentionTurnStartDecision::Unresolved
        );
        assert_eq!(scene.row(binding), before, "nothing was written");
    }

    /// STORE-ONLY INITIALIZATION. A binding's first record is written by the
    /// store with the binding, at each of the three creating sites and in
    /// both stores; a store with no ledger writes none; and the machine
    /// refuses a second first record.
    #[tokio::test]
    async fn attention_ledger_row_is_written_only_by_the_creating_transaction() {
        let scene = Durable::new(true);

        // Goal creation.
        let (item, created) = scene.goal("created with its item").await;
        let created_row = scene.row(&created).expect("the goal's binding has its row");
        assert_eq!(created_row.weighing, baselined_at(item.revision));
        assert_eq!(created_row.row_revision, 1);
        assert_eq!(created_row.item_id, item.id.as_str());
        assert_eq!(created_row.target_key, created.target.target_key());

        // Binding an existing item.
        let bound = scene.bind(&item, session_target()).await;
        assert_eq!(
            scene
                .row(&bound)
                .expect("the bound binding has its row")
                .weighing,
            baselined_at(item.revision)
        );

        // A reassign's replacement; the replaced binding's row is untouched.
        let (replaced, replacement) = scene.reassign(&created, session_target()).await;
        assert_eq!(scene.row(&replaced), Some(created_row.clone()));
        assert_eq!(
            scene
                .row(&replacement)
                .expect("the replacement has its row")
                .weighing,
            baselined_at(item.revision)
        );

        // A second first record: the machine has no arm for it.
        let again = super::apply_weighing(
            &replacement,
            created_row.weighing,
            attention_dsl::WorkAttentionLifecycleInput::InitializeAttentionWeighing {
                origin: attention_dsl::AttentionWeighingOrigin::BindingCreated,
                item_revision: item.revision,
                creator: attention_dsl::AttentionBindingCreator::NotStated,
                mode: attention_dsl::WorkAttentionMode::Pursue,
                replaced_record: attention_dsl::AttentionWeighingRecord::NoRecord,
                replaced_weighed_item_revision: 0,
            },
        )
        .map(|(weighing, _)| weighing);
        assert_machine_refused("a second first record", &again);

        // A file with no ledger: no row, a typed refusal, and no table.
        let bare = Durable::new(false);
        let (_, unrecorded) = bare.goal("a file with no ledger").await;
        assert!(matches!(
            bare.store.attention_ledger_row(
                &unrecorded.work_ref.realm_id,
                &unrecorded.work_ref.namespace,
                &unrecorded.binding_id,
            ),
            Err(AttentionLedgerError::NoLedger)
        ));
        assert!(matches!(
            bare.mark(&unrecorded),
            Err(AttentionLedgerError::NoLedger)
        ));
        let ledger_objects: i64 = bare
            .raw()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'workgraph_attention_weighing%'",
                [],
                |row| row.get(0),
            )
            .expect("the file's objects");
        assert_eq!(ledger_objects, 0);

        // The memory store: no ledger, no record; with it, the same first
        // record.
        let memory = Arc::new(MemoryWorkGraphStore::new());
        let service =
            WorkGraphService::with_scope(memory.clone(), "realm", WorkNamespace::default());
        let goal = service
            .create_goal(goal_request(
                "a memory store with no ledger",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("create goal");
        assert_eq!(
            memory
                .attention_ledger_row(
                    &goal.item.realm_id,
                    &goal.item.namespace,
                    &goal.attention.binding_id
                )
                .await,
            None
        );
        memory.ensure_attention_weighing_ledger().await;
        let goal = service
            .create_goal(goal_request(
                "a memory store with its ledger",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("create goal");
        let memory_row = memory
            .attention_ledger_row(
                &goal.item.realm_id,
                &goal.item.namespace,
                &goal.attention.binding_id,
            )
            .await
            .expect("the memory store's first row");
        assert_eq!(memory_row.weighing, baselined_at(goal.item.revision));
        assert_eq!(memory_row.row_revision, 1);
    }

    /// MISSING AND OLDER. A binding whose row is gone (which is also what a
    /// binding made by a binary that does not know the ledger looks like) and
    /// a binding older than the ledger have no record: nothing is marked,
    /// started or completed for them, and nothing writes a row.
    #[tokio::test]
    async fn attention_start_and_mark_are_refused_for_a_binding_with_no_ledger_row() {
        // The binding row stands, its ledger row does not.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its row removed").await;
        let item = scene.move_item(&item).await;
        scene.remove_row(&binding);
        assert_closed_with_no_row(&scene, &binding, &item);

        // A binding older than the ledger: nothing baselines it when the
        // ledger is created.
        let scene = Durable::new(false);
        let (item, binding) = scene.goal("older than the ledger").await;
        scene
            .store
            .ensure_attention_weighing_ledger()
            .expect("the ledger");
        let item = scene.move_item(&item).await;
        assert_closed_with_no_row(&scene, &binding, &item);

        // And it stays so across a reopen.
        let scene = scene.reopen();
        assert_closed_with_no_row(&scene, &binding, &item);
    }

    /// RESTORED, as far as the file shows it. A row ahead of its item, a row
    /// that names another item or target than its binding's, and a row of an
    /// older epoch are not trusted.
    #[tokio::test]
    async fn attention_start_is_refused_for_an_untrusted_row() {
        // Ahead of its item.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ahead of its item").await;
        let item = scene.move_item(&item).await;
        let row = scene.row(&binding).expect("row");
        let ahead = AttentionWeighing {
            weighed_item_revision: item.revision + 5,
            ..row.weighing
        };
        scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = ?1 WHERE binding_id = ?2",
                rusqlite::params![
                    serde_json::to_string(&ahead).expect("json"),
                    binding.binding_id.as_str()
                ],
            )
            .expect("write the row");
        assert_untrusted(&scene, &binding, &item);

        // Another item than its binding's.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("another item").await;
        let item = scene.move_item(&item).await;
        scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET item_id = 'another-item' WHERE binding_id = ?1",
                rusqlite::params![binding.binding_id.as_str()],
            )
            .expect("write the row");
        assert_untrusted(&scene, &binding, &item);

        // Another target than its binding's.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("another target").await;
        let item = scene.move_item(&item).await;
        scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET target_key = 'session:another' WHERE binding_id = ?1",
                rusqlite::params![binding.binding_id.as_str()],
            )
            .expect("write the row");
        assert_untrusted(&scene, &binding, &item);

        // An older epoch: the store is told it was put back from an older
        // copy. Every row written before is closed, across a reopen too; a
        // goal created afterwards is of the new epoch and weighed as ever.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("an older epoch").await;
        let item = scene.move_item(&item).await;
        let epoch = scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declaration");
        assert_eq!(epoch, 2);
        assert_untrusted(&scene, &binding, &item);
        let scene = scene.reopen();
        assert_untrusted(&scene, &binding, &item);
        let (fresh_item, fresh) = scene.goal("created after the declaration").await;
        assert_eq!(scene.row(&fresh).expect("row").epoch, 2);
        let fresh_item = scene.start_a_turn(&fresh, &fresh_item).await;
        assert_eq!(
            scene
                .row(&fresh)
                .expect("row")
                .weighing
                .weighed_item_revision,
            fresh_item.revision
        );
    }

    /// AN UNRESOLVED START ACROSS A RESTART. A record at "started" is read
    /// back as written by a new store object over the same file: nothing is
    /// started again, at the old revision or a newer one, under the passed
    /// count or the current one, and no mark reopens it.
    #[tokio::test]
    async fn attention_started_record_is_read_back_started_after_reopen_and_starts_nothing() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("started, then a restart").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        assert_eq!(
            started.weighing,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Started,
                weighed_item_revision: item.revision,
                bound_claimed_at_utc_ms: 0,
                starts: 1,
                started_claimed_at_utc_ms: 0,
                incomplete_end_starts: 0,
                marked_item_revision: 0,
                ..Default::default()
            }
        );

        let scene = scene.reopen();
        assert_eq!(scene.row(&binding), Some(started.clone()));
        for offered in [0, 1] {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::AlreadyStarted
            );
        }
        assert!(
            scene
                .mark(&binding)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a mark does not reopen a started record"
        );
        let moved = scene.move_item(&item).await;
        for offered in [0, 1] {
            assert_eq!(
                scene.decide(&binding, &moved, offered),
                AttentionTurnStartDecision::AlreadyStarted
            );
        }
        assert_eq!(scene.row(&binding), Some(started));
    }

    /// Rewrite a stored binding so that it no longer decodes as a binding
    /// but is still JSON and still names its item.
    fn damage_binding_keeping_its_item(scene: &Durable, binding: &WorkAttentionBinding) {
        let conn = scene.raw();
        let stored: String = conn
            .query_row(
                "SELECT attention_json FROM workgraph_attention WHERE binding_id = ?1",
                rusqlite::params![binding.binding_id.as_str()],
                |row| row.get(0),
            )
            .expect("the stored binding");
        let mut value: serde_json::Value = serde_json::from_str(&stored).expect("json");
        value
            .as_object_mut()
            .expect("an object")
            .remove("target")
            .expect("the binding's target");
        let changed = conn
            .execute(
                "UPDATE workgraph_attention SET attention_json = ?1 WHERE binding_id = ?2",
                rusqlite::params![value.to_string(), binding.binding_id.as_str()],
            )
            .expect("damage the binding");
        assert_eq!(changed, 1);
    }

    /// Rewrite a stored binding so that it is not JSON at all.
    fn damage_binding_beyond_json(scene: &Durable, binding: &WorkAttentionBinding) {
        let changed = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention SET attention_json = 'not json' WHERE binding_id = ?1",
                rusqlite::params![binding.binding_id.as_str()],
            )
            .expect("damage the binding");
        assert_eq!(changed, 1);
    }

    fn record_of(
        scene: &Durable,
        binding: &WorkAttentionBinding,
    ) -> Option<attention_dsl::AttentionWeighingRecord> {
        scene.row(binding).map(|row| row.weighing.record)
    }

    /// THE LEDGER REFUSES NO CREATING ACT. Creating a goal, binding an item
    /// once more and reassigning are released acts: beside a stored binding
    /// that does not decode they still succeed. A damaged binding of another
    /// item, with its ledger row or without one, is not this item's and
    /// changes nothing; a damaged binding of the same item is closed like a
    /// row that cannot be read, so the new binding begins unresolved; a
    /// binding with no ledger row that is not JSON at all has an unknown
    /// item and is closed for every item of its realm and namespace.
    #[tokio::test]
    async fn attention_creating_acts_are_never_refused_by_the_ledger() {
        let scene = Durable::new(true);
        let (_, with_row) = scene.goal("another item, its binding damaged").await;
        let (_, without_row) = scene.goal("another item, damaged, no row").await;
        damage_binding_keeping_its_item(&scene, &with_row);
        damage_binding_keeping_its_item(&scene, &without_row);
        scene.remove_row(&without_row);

        let (item, created) = scene.goal("created beside damaged bindings").await;
        let bound = scene.bind(&item, session_target()).await;
        let (_, replacement) = scene.reassign(&created, session_target()).await;
        for binding in [&created, &bound, &replacement] {
            assert_eq!(
                record_of(&scene, binding),
                Some(attention_dsl::AttentionWeighingRecord::Baselined),
                "a damaged binding of another item changes nothing"
            );
        }

        // A damaged binding of the same item.
        damage_binding_keeping_its_item(&scene, &bound);
        let beside = scene.bind(&item, session_target()).await;
        assert_eq!(
            scene.row(&beside).map(|row| row.weighing),
            Some(unresolved())
        );
        let (_, next) = scene.reassign(&replacement, session_target()).await;
        assert_eq!(scene.row(&next).map(|row| row.weighing), Some(unresolved()));

        // Not JSON at all, with its ledger row: the ledger knows its item,
        // and it is another item's.
        let scene = Durable::new(true);
        let (_, garbled) = scene.goal("not JSON any more, with its row").await;
        damage_binding_beyond_json(&scene, &garbled);
        let (_, created) = scene.goal("created beside it").await;
        assert_eq!(
            record_of(&scene, &created),
            Some(attention_dsl::AttentionWeighingRecord::Baselined)
        );

        // Not JSON at all and with no ledger row: nothing says whose it is.
        scene.remove_row(&garbled);
        let (_, created) = scene.goal("created beside an unknown binding").await;
        assert_eq!(
            scene.row(&created).map(|row| row.weighing),
            Some(unresolved())
        );
    }

    /// A LEDGER THAT CANNOT BE READ TAKES NO ROW AND REFUSES NO CREATING ACT.
    /// With a ledger's head that cannot be read (its epoch is no number;
    /// a head row that is gone is no ledger at all), and with a ledger of a
    /// version this binary does not know, the three creating acts succeed
    /// and write no
    /// row; the new bindings have no record, and every weighing call is
    /// refused with the reason: a head that cannot be read, or the unknown
    /// version, which is not "no ledger".
    #[tokio::test]
    async fn attention_creating_acts_write_no_row_into_a_ledger_they_cannot_read() {
        let scene = Durable::new(true);
        let (item, before) = scene.goal("created before the head was lost").await;
        let rows_before = scene.ledger_rows();
        let lost = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing_head SET epoch = 'lost'",
                [],
            )
            .expect("lose the head");
        assert_eq!(lost, 1);
        let (_, created) = scene.goal("created with no head").await;
        let bound = scene.bind(&item, session_target()).await;
        let (_, replacement) = scene.reassign(&before, session_target()).await;
        assert_eq!(
            scene.ledger_rows(),
            rows_before,
            "no row is written into a ledger whose head cannot be read"
        );
        for binding in [&before, &created, &bound, &replacement] {
            assert!(
                matches!(scene.mark(binding), Err(AttentionLedgerError::Store(_))),
                "nothing is weighed while the head cannot be read"
            );
        }

        let scene = Durable::new(true);
        let (item, before) = scene.goal("created before the ledger moved on").await;
        let rows_before = scene.ledger_rows();
        let moved = scene
            .raw()
            .execute(
                "UPDATE meerkat_schema SET version = 3
                  WHERE domain = 'workgraph-attention-weighing'",
                [],
            )
            .expect("a later ledger version");
        assert_eq!(moved, 1);
        let scene = scene.reopen();
        let (_, created) = scene.goal("created beside a later ledger").await;
        let bound = scene.bind(&item, session_target()).await;
        let (_, replacement) = scene.reassign(&before, session_target()).await;
        assert_eq!(
            scene.ledger_rows(),
            rows_before,
            "no row is written into a ledger of an unknown version"
        );
        for binding in [&before, &created, &bound, &replacement] {
            assert!(
                matches!(
                    scene.mark(binding),
                    Err(AttentionLedgerError::UnknownLedgerVersion { version: 3 })
                ),
                "a ledger of an unknown version is reported as that"
            );
        }
    }

    async fn memory_bind(scene: &Scene) -> WorkAttentionBinding {
        scene
            .service
            .bind_goal_attention(GoalBindExistingRequest {
                item_id: scene.item.id.clone(),
                expected_item_revision: scene.item.revision,
                realm_id: None,
                namespace: None,
                target: session_target(),
                mode: WorkAttentionMode::Pursue,
                delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                projection_policy: AttentionProjectionPolicy::default(),
            })
            .await
            .expect("bind")
            .attention
    }

    /// The break-glass reassign of the scene's binding: the replaced binding
    /// and its replacement.
    async fn memory_reassign(scene: &Scene) -> (WorkAttentionBinding, WorkAttentionBinding) {
        memory_reassign_of(scene, &scene.binding, scene.binding_revision()).await
    }

    /// The break-glass reassign of one binding of the scene's item, at the
    /// revision the binding stands at.
    async fn memory_reassign_of(
        scene: &Scene,
        binding: &WorkAttentionBinding,
        expected_revision: u64,
    ) -> (WorkAttentionBinding, WorkAttentionBinding) {
        let reassigned = scene
            .service
            .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision,
                target: session_target(),
                principal: "operator".to_string(),
                reason: "the row replaces the binding".to_string(),
            })
            .await
            .expect("reassign");
        (reassigned.previous, reassigned.attention)
    }

    async fn memory_row(scene: &Scene, binding: &WorkAttentionBinding) -> AttentionLedgerRow {
        scene
            .store
            .attention_ledger_row(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
            )
            .await
            .expect("a ledger row")
    }

    /// THE MEMORY STORE'S OTHER TWO CREATING SITES. Binding an item once
    /// more and reassigning write the new binding's first row under the one
    /// rule there too: baselined with nothing unresolved and nothing owed
    /// to the replaced binding; over a replaced binding that was owed a
    /// turn, by who made the replacement (owed, baselined, unresolved);
    /// unresolved beside a started row; and the replaced binding's row
    /// untouched.
    #[tokio::test]
    async fn attention_memory_store_initializes_bind_and_reassign_under_the_one_rule() {
        let scene = Scene::new("memory, nothing unresolved").await;
        let bound = memory_bind(&scene).await;
        assert_eq!(
            memory_row(&scene, &bound).await.weighing.record,
            attention_dsl::AttentionWeighingRecord::Baselined
        );
        // The binding made just now stands at the item's revision: it was
        // owed nothing, and its replacement is baselined.
        let (_, replacement) =
            memory_reassign_of(&scene, &bound, bound.machine_state.revision).await;
        assert_eq!(
            memory_row(&scene, &replacement).await.weighing.record,
            attention_dsl::AttentionWeighingRecord::Baselined
        );
        // The scene's own binding stands behind its item (the scene wrote
        // the item once). Its replacement begins by who made it: owed when
        // another than its target made it, baselined when its target did,
        // unresolved when the creating act does not say.
        for (creator, expected) in [
            (
                crate::store::AttentionBindingCreator::AnotherThanTheTarget,
                attention_dsl::AttentionWeighingRecord::NeverWeighed,
            ),
            (
                crate::store::AttentionBindingCreator::Target,
                attention_dsl::AttentionWeighingRecord::Baselined,
            ),
            (
                crate::store::AttentionBindingCreator::NotStated,
                attention_dsl::AttentionWeighingRecord::Unresolved,
            ),
        ] {
            let scene = Scene::new("memory, replaced behind its item").await;
            let (replaced, replacement) =
                reassign_made_by(scene.store.as_ref(), &scene.item, &scene.binding, creator).await;
            assert_eq!(
                memory_row(&scene, &replaced).await.weighing.record,
                attention_dsl::AttentionWeighingRecord::Baselined,
                "the replaced binding's row is untouched"
            );
            assert_eq!(
                memory_row(&scene, &replacement).await.weighing.record,
                expected,
                "{creator:?}"
            );
        }

        let scene = Scene::new("memory, beside a started row").await;
        let now = Utc::now();
        scene.mark_at(now).await;
        assert_eq!(
            scene.decide_at(scene.item.revision, 0, now).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let started = memory_row(&scene, &scene.binding).await;
        let bound = memory_bind(&scene).await;
        assert_eq!(memory_row(&scene, &bound).await.weighing, unresolved());
        let (replaced, replacement) = memory_reassign(&scene).await;
        assert_eq!(
            memory_row(&scene, &replacement).await.weighing,
            unresolved()
        );
        assert_eq!(
            memory_row(&scene, &replaced).await,
            started,
            "the replaced binding's row is untouched"
        );
    }

    /// THE PRUNE LEAVES A BINDING WHOSE RECORD STILL NEEDS IT. A completion,
    /// a withdrawal and a reconciliation each read the binding, so a record
    /// whose binding is gone could leave "started" by no act. The store's
    /// prune therefore leaves a replaced binding whose record is "started"
    /// and writes nothing in the ledger. The turn that ran ends: its
    /// completion is accepted for the replaced binding. Then the prune
    /// removes the binding, still writing nothing in the ledger: the row
    /// stays and the next binding of the item reads it. The memory store
    /// keeps the same rule.
    #[tokio::test]
    async fn attention_prune_leaves_a_binding_whose_record_still_needs_it() {
        async fn prune_all(service: &WorkGraphService) -> u64 {
            service
                .prune_terminal_attention(AttentionPruneRequest::default())
                .await
                .expect("prune")
                .pruned
        }
        async fn stored(service: &WorkGraphService, binding: &WorkAttentionBinding) -> bool {
            service
                .attention_binding(AttentionBindingRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .is_ok()
        }

        let scene = Durable::new(true);
        let (item, first) = scene.goal("pruned while its start is open").await;
        let item = scene.start_a_turn(&first, &item).await;
        let (replaced, second) = scene.reassign(&first, session_target()).await;
        let started = scene.row(&replaced).expect("row");
        let rows_before = scene.ledger_rows();

        assert_eq!(
            prune_all(&scene.service).await,
            0,
            "a binding whose record is started is left"
        );
        assert!(stored(&scene.service, &replaced).await);
        assert_eq!(scene.ledger_rows(), rows_before);
        assert_eq!(scene.row(&replaced), Some(started));
        assert_closed_unresolved(&scene, &second, &item);

        scene
            .complete(&replaced, item.revision, 0)
            .expect("the completion of the replaced binding's turn");
        let rows_after = scene.ledger_rows();
        assert_eq!(
            prune_all(&scene.service).await,
            1,
            "its record settled, the replaced binding is pruned"
        );
        assert!(!stored(&scene.service, &replaced).await);
        assert_eq!(
            scene.ledger_rows(),
            rows_after,
            "the prune writes nothing in the ledger"
        );
        assert_eq!(
            record_of(&scene, &replaced),
            Some(attention_dsl::AttentionWeighingRecord::Weighed)
        );
        let beside = scene.bind(&item, session_target()).await;
        assert_closed_unresolved(&scene, &beside, &item);

        // The same through the reconciliation: the prune leaves the
        // replaced binding, the reconciliation reaches it and resolves its
        // record, and the prune then removes it.
        let (item, first) = scene.goal("pruned while its start is unreconciled").await;
        let item = scene.start_a_turn(&first, &item).await;
        let (replaced, _) = scene.reassign(&first, session_target()).await;
        assert_eq!(prune_all(&scene.service).await, 0);
        let item = scene.item(&item).await;
        reconcile(&scene, &replaced, &reconciliation(&replaced, &item, 1))
            .expect("the reconciliation reaches the replaced binding");
        assert_eq!(
            record_of(&scene, &replaced),
            Some(attention_dsl::AttentionWeighingRecord::Baselined)
        );
        assert_eq!(prune_all(&scene.service).await, 1);
        assert!(!stored(&scene.service, &replaced).await);

        // The memory store.
        let scene = Scene::new("pruned in memory while its start is open").await;
        let revision = scene.item.revision;
        assert_eq!(
            scene.decide_at(revision, 0, Utc::now()).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let (replaced, _) = memory_reassign(&scene).await;
        assert_eq!(prune_all(&scene.service).await, 0);
        assert!(stored(&scene.service, &replaced).await);
        scene
            .complete(revision, 0)
            .await
            .expect("the completion of the replaced binding's turn");
        assert_eq!(prune_all(&scene.service).await, 1);
        assert!(!stored(&scene.service, &replaced).await);
        assert_eq!(
            memory_row(&scene, &replaced).await.weighing.record,
            attention_dsl::AttentionWeighingRecord::Weighed
        );
    }

    /// AN UNRESOLVED START ACROSS A REASSIGNMENT. The replaced binding's
    /// "started" row is never erased, and the replacement begins unresolved:
    /// by the break-glass form and by the ordinary one, to another target and
    /// back to the first, and through two replacements in a row.
    #[tokio::test]
    async fn attention_reassign_leaves_the_started_row_and_opens_the_replacement_unresolved() {
        let scene = Durable::new(true);
        let first_target = session_target();
        let (item, first) = scene
            .goal_for(
                "reassigned while started",
                WorkAttentionMode::Pursue,
                first_target.clone(),
            )
            .await;
        let item = scene.start_a_turn(&first, &item).await;
        let started = scene.row(&first).expect("row");

        // To another target.
        let (replaced, second) = scene.reassign(&first, session_target()).await;
        assert_eq!(scene.row(&replaced), Some(started.clone()));
        assert_closed_unresolved(&scene, &second, &item);

        // A second replacement in a row: unresolved passes on.
        let (_, third) = scene.reassign(&second, session_target()).await;
        assert_closed_unresolved(&scene, &third, &item);

        // And back to the first target.
        let (_, back) = scene.reassign(&third, first_target).await;
        assert_closed_unresolved(&scene, &back, &item);
        assert_eq!(scene.row(&replaced), Some(started));

        // The ordinary form, by a coordinating binding's own projection.
        let (item, coordinating) = scene
            .goal_for(
                "reassigned by the member that coordinates it",
                WorkAttentionMode::Coordinate,
                session_target(),
            )
            .await;
        let item = scene.start_a_turn(&coordinating, &item).await;
        let started = scene.row(&coordinating).expect("row");
        let projection = scene
            .service
            .attention_projection(AttentionProjectionRequest {
                binding_id: coordinating.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("projection")
            .projection;
        let reassigned = scene
            .service
            .reassign_attention(AttentionReassignRequest {
                binding_id: coordinating.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: coordinating.machine_state.revision,
                authority_projection: projection,
                target: session_target(),
            })
            .await
            .expect("reassign");
        assert_eq!(scene.row(&reassigned.previous), Some(started));
        assert_closed_unresolved(&scene, &reassigned.attention, &item);
    }

    /// THE EXACT COMPLETION. A completion completes only its own start: the
    /// count must be the offer's plus one. A completion of an earlier start
    /// and one of a start that was never made are refused, before and after
    /// a reopen, and the started turn's own completion is accepted after it.
    #[tokio::test]
    async fn attention_completion_completes_only_its_own_start() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("the exact completion").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene
            .complete(&binding, item.revision, 0)
            .expect("the first turn's completion");
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        assert_eq!(started.weighing.starts, 2);

        // Offered under 0: the first start's completion, arriving late.
        // Offered under 2: a start that was never made.
        for offered in [0, 2] {
            assert!(
                scene
                    .complete(&binding, item.revision, offered)
                    .as_ref()
                    .is_err_and(machine_refused_through_the_store),
                "a completion offered under {offered} completes nothing"
            );
            assert_eq!(scene.row(&binding), Some(started.clone()));
        }

        let scene = scene.reopen();
        for offered in [0, 2] {
            assert!(
                scene
                    .complete(&binding, item.revision, offered)
                    .as_ref()
                    .is_err_and(machine_refused_through_the_store),
                "after a reopen, a completion offered under {offered} completes nothing"
            );
            assert_eq!(scene.row(&binding), Some(started.clone()));
        }
        let weighed = scene
            .complete(&binding, item.revision, 1)
            .expect("the second turn's own completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Weighed,
                ..started.weighing
            }
        );
    }

    fn end_turn(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        end: &AttentionTurnEnd,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        scene.store.record_attention_turn_ended(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
            end,
        )
    }

    /// A started turn whose run ended without completing after a request
    /// was staged. Without the receipt's positive word nothing is written.
    /// With it the record is closed at "ended incomplete" and the old start
    /// is over: its completion is refused and nothing starts while the item
    /// only moves. One turn starts, under the next count, once a write by
    /// another is marked past the started revision. The marker of the
    /// incomplete end stays through that start and its completion; only an
    /// act that says it acknowledges the end, and names its count, clears
    /// it, and the receipt says so.
    #[tokio::test]
    async fn attention_turn_ended_incomplete_is_closed_until_anothers_write_is_marked() {
        use attention_dsl::AttentionRunTerminal as Terminal;
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a run that ended incomplete").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        let end = AttentionTurnEnd {
            item_revision: item.revision,
            offered_starts: 0,
            terminal: Terminal::EndedWithoutCompleting,
            stage_attempts: 1,
            receipt_names_the_start: true,
        };

        let refused = [
            (
                "no terminal on record",
                AttentionTurnEnd {
                    terminal: Terminal::NoneOnRecord,
                    ..end
                },
            ),
            (
                "a completed run",
                AttentionTurnEnd {
                    terminal: Terminal::Completed,
                    ..end
                },
            ),
            (
                "a receipt of another input",
                AttentionTurnEnd {
                    receipt_names_the_start: false,
                    ..end
                },
            ),
            (
                "another count",
                AttentionTurnEnd {
                    offered_starts: 1,
                    ..end
                },
            ),
            (
                "another revision",
                AttentionTurnEnd {
                    item_revision: item.revision - 1,
                    ..end
                },
            ),
        ];
        for (case, facts) in refused {
            assert!(
                end_turn(&scene, &binding, &facts)
                    .as_ref()
                    .is_err_and(machine_refused_through_the_store),
                "{case}: the end is refused"
            );
            assert_eq!(
                scene.row(&binding),
                Some(started.clone()),
                "{case}: nothing is written"
            );
        }

        let ended = end_turn(&scene, &binding, &end).expect("the incomplete end");
        assert_eq!(
            ended,
            AttentionWeighing {
                record: Record::EndedIncomplete,
                incomplete_end_starts: 1,
                ..started.weighing
            }
        );
        assert!(
            scene
                .complete(&binding, item.revision, 0)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "the ended start takes no completion"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::EndedIncomplete
        );

        // The item moves and nobody says whose write it was: nothing starts.
        let item = scene.move_item(&item).await;
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::EndedIncomplete
        );
        assert_eq!(scene.row(&binding).map(|row| row.weighing), Some(ended));

        // A write by another is marked: one turn, under the next count.
        let marked = scene.mark(&binding).expect("the mark of another's write");
        assert_eq!(
            marked,
            AttentionWeighing {
                marked_item_revision: item.revision,
                ..ended
            }
        );
        assert!(
            scene
                .mark(&binding)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a mark at the same revision writes nothing"
        );
        assert!(
            matches!(
                scene.decide(&binding, &item, 0),
                AttentionTurnStartDecision::Refused { .. }
            ),
            "the ended start's count is never used again"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        let restarted = scene.row(&binding).expect("row").weighing;
        assert_eq!(restarted.record, Record::Started);
        assert_eq!(restarted.weighed_item_revision, item.revision);
        assert_eq!(
            restarted.marked_item_revision, item.revision,
            "the start keeps the mark it was made for"
        );
        assert_eq!(restarted.started_over_record, Record::EndedIncomplete);
        assert_eq!(restarted.incomplete_end_starts, 1);

        let weighed = scene
            .complete(&binding, item.revision, 1)
            .expect("the later turn's completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: Record::Weighed,
                marked_item_revision: 0,
                started_over_record: Record::NoRecord,
                started_over_item_revision: 0,
                ..restarted
            },
            "the marker stays through the later start and its completion; the mark does not"
        );

        // Only the act that says so, and names the ended start, clears it.
        let named_wrongly = AttentionReconciliation {
            acknowledges_incomplete_end: true,
            ..reconciliation(&binding, &item, 2)
        };
        assert!(
            reconcile(&scene, &binding, &named_wrongly)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "an acknowledgment of another count clears nothing"
        );
        assert!(
            reconcile(&scene, &binding, &reconciliation(&binding, &item, 2))
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "an ordinary reconciliation takes no weighed record"
        );
        assert_eq!(scene.row(&binding).map(|row| row.weighing), Some(weighed));
        assert_eq!(receipts(&scene), Vec::new());

        let acknowledging = AttentionReconciliation {
            acknowledges_incomplete_end: true,
            ..reconciliation(&binding, &item, 1)
        };
        let acknowledged = reconcile(&scene, &binding, &acknowledging).expect("the acknowledgment");
        assert_eq!(
            acknowledged,
            AttentionWeighing {
                record: Record::Baselined,
                incomplete_end_starts: 0,
                ..weighed
            },
            "the acknowledgment clears the marker and settles the record at the item's revision"
        );
        assert_eq!(
            receipts(&scene),
            vec![AttentionReconciliationReceipt {
                acknowledged_incomplete_end_starts: 1,
                ..receipt(&binding, item.revision, 2, Record::Weighed)
            }]
        );
    }

    /// The end of the start decided at `item_revision` under
    /// `offered_starts`, as a receipt that names the start and counts one
    /// stage attempt says it.
    fn incomplete_end(item_revision: u64, offered_starts: u64) -> AttentionTurnEnd {
        AttentionTurnEnd {
            item_revision,
            offered_starts,
            terminal: attention_dsl::AttentionRunTerminal::EndedWithoutCompleting,
            stage_attempts: 1,
            receipt_names_the_start: true,
        }
    }

    fn end_refused(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        end: &AttentionTurnEnd,
    ) -> bool {
        end_turn(scene, binding, end)
            .as_ref()
            .is_err_and(machine_refused_through_the_store)
    }

    /// The incomplete end is taken only while continuity is carried, on a
    /// record the ledger's evidence carries and for an Active binding.
    /// Refused, it writes nothing and the record stays started: it is then
    /// the operator's, as before.
    #[tokio::test]
    async fn attention_turn_end_is_refused_off_a_carried_trusted_active_record() {
        use attention_dsl::AttentionWeighingRecord as Record;

        // Not carried: the witness the store holds is of another ledger.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended on a ledger that is not carried").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        let head = scene.store.attention_ledger_head().expect("the head");
        scene.witness.seat_on(&AttentionLedgerHeadFacts {
            store_identity: "another ledger".to_string(),
            ..head
        });
        assert!(
            end_refused(&scene, &binding, &incomplete_end(item.revision, 0)),
            "not carried: the end is refused"
        );
        assert_eq!(scene.row(&binding), Some(started));
        assert_eq!(head_counts(&scene), (1, 0));

        // Not trusted: the row is of an older epoch after a declared restore.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended after a declared restore").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declaration");
        assert!(
            end_refused(&scene, &binding, &incomplete_end(item.revision, 0)),
            "an older epoch: the end is refused"
        );
        assert_eq!(scene.row(&binding), Some(started));

        // Not Active: the binding was paused while its turn ran.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended while paused").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        scene
            .service
            .pause_attention(AttentionPauseRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: binding.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause");
        assert!(
            end_refused(&scene, &binding, &incomplete_end(item.revision, 0)),
            "a paused binding: the end is refused"
        );
        assert_eq!(scene.row(&binding), Some(started.clone()));
        assert_eq!(started.weighing.record, Record::Started);
        assert_eq!(head_counts(&scene), (1, 0));
    }

    /// A run that ended with positive proof that no request was ever staged
    /// started nothing: the record is left exactly as the withdrawal of a
    /// start leaves it, and the turn is owed once under the next count. The
    /// count alone proves nothing: without a receipt that names the start
    /// and says it ended without completing, nothing is written.
    #[tokio::test]
    async fn attention_turn_that_staged_no_request_is_left_as_a_withdrawal_leaves_it() {
        use attention_dsl::AttentionRunTerminal as Terminal;
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, withdrawn_binding) = scene.goal("a start that is withdrawn").await;
        let item = scene.start_a_turn(&withdrawn_binding, &item).await;
        let withdrawn = scene
            .store
            .withdraw_attention_turn_start(
                &withdrawn_binding.work_ref.realm_id,
                &withdrawn_binding.work_ref.namespace,
                &withdrawn_binding.binding_id,
                item.revision,
                0,
            )
            .expect("the withdrawal");

        let (item, binding) = scene.goal("a run that staged nothing").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        let never_staged = AttentionTurnEnd {
            stage_attempts: 0,
            ..incomplete_end(item.revision, 0)
        };
        let unproven = [
            (
                "a receipt of another input",
                AttentionTurnEnd {
                    receipt_names_the_start: false,
                    ..never_staged
                },
            ),
            (
                "no terminal on record",
                AttentionTurnEnd {
                    terminal: Terminal::NoneOnRecord,
                    ..never_staged
                },
            ),
            (
                "a completed run",
                AttentionTurnEnd {
                    terminal: Terminal::Completed,
                    ..never_staged
                },
            ),
        ];
        for (case, facts) in unproven {
            assert!(
                end_refused(&scene, &binding, &facts),
                "{case}: nothing is taken from a zero count alone"
            );
            assert_eq!(scene.row(&binding), Some(started.clone()), "{case}");
        }

        let ended = end_turn(&scene, &binding, &never_staged).expect("the end that staged nothing");
        assert_eq!(ended, withdrawn, "exactly what the withdrawal leaves");
        assert_eq!(ended.record, Record::NeverWeighed);
        assert_eq!(ended.starts, 1);
        assert_eq!(ended.incomplete_end_starts, 0);
        assert_eq!(
            scene.decide(&binding, &item, 0),
            scene.decide(&withdrawn_binding, &item, 0),
            "the spent count starts nothing for either"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
    }

    /// After an incomplete end the old start is over and nothing starts on
    /// the machine's own reading of the item: not at the started revision
    /// under any count, not once the item moved, not for a write the pursuit
    /// calls a pursuer's, not under a new claim. The record stays as the end
    /// left it.
    #[tokio::test]
    async fn attention_ended_incomplete_starts_nothing_until_a_write_is_positively_anothers() {
        use attention_dsl::AttentionAttemptVerdict as Attempt;
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("closed after an incomplete end").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started_at = item.revision;
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            Attempt::HandOverAgain
        );
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, NOT_STATED),
            Attempt::DoNotResubmit
        );

        let ended =
            end_turn(&scene, &binding, &incomplete_end(started_at, 0)).expect("the incomplete end");
        for deduplication in [STATED, NOT_STATED] {
            assert_eq!(
                attempt(&scene, &binding, 1, TARGET, deduplication),
                Attempt::NotThisAttempt,
                "the ended start is never handed over again"
            );
        }
        assert!(
            end_refused(&scene, &binding, &incomplete_end(started_at, 0)),
            "the end is recorded once"
        );
        assert!(
            scene
                .store
                .withdraw_attention_turn_start(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    started_at,
                    0,
                )
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "the ended start takes no withdrawal"
        );
        for offered in 0..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::EndedIncomplete,
                "at the started revision, offered under {offered}"
            );
        }

        // The binding's own target writes the item, named: the store moves
        // no record whose start ended incomplete, and nothing is owed for
        // the write.
        let ended_row = scene.row(&binding);
        let item = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            Utc::now(),
            written_by(member_of(&binding)),
        )
        .await
        .expect("the target's own write is made");
        assert_eq!(
            scene.row(&binding),
            ended_row,
            "the target's own write is not weighed on an ended record"
        );
        for offered in 0..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::EndedIncomplete,
                "past the started revision, offered under {offered}"
            );
        }
        assert_eq!(scene.row(&binding).map(|row| row.weighing), Some(ended));

        // The target claims the item: the record is bound to the claim and
        // stays closed.
        let owner = WorkOwner::new(binding.target.owner_key().expect("target key"));
        let item = scene.claim(&item, owner).await;
        for offered in 0..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::EndedIncomplete,
                "under the target's claim, offered under {offered}"
            );
        }
        let closed = scene.row(&binding).expect("row").weighing;
        assert_eq!(closed.record, Record::EndedIncomplete);
        assert_eq!(closed.weighed_item_revision, started_at);
        assert_eq!(closed.starts, 1);
        assert_eq!(closed.incomplete_end_starts, 1);
        assert_eq!(closed.marked_item_revision, 0);
        assert_eq!(head_counts(&scene), (1, 1));
    }

    /// The marker of an incomplete end stays through an ordinary
    /// reconciliation, which baselines the record and clears what was owed.
    /// Only an act that says it acknowledges the end clears the marker: with
    /// the host's grant, on the named record, fenced by the item's revision
    /// and naming the count of the start that ended. On a record that still
    /// stands at the end the same act baselines and clears at once. Each
    /// receipt says what its act did.
    #[tokio::test]
    async fn attention_incomplete_end_marker_is_cleared_only_by_the_acknowledging_act() {
        use attention_dsl::AttentionReconciliationGrant as Grant;
        use attention_dsl::AttentionReconciliationScope as Scope;
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("reconciled, then acknowledged").await;
        let item = scene.start_a_turn(&binding, &item).await;
        end_turn(&scene, &binding, &incomplete_end(item.revision, 0)).expect("the incomplete end");
        let item = scene.move_item(&item).await;
        let marked = scene.mark(&binding).expect("the mark of another's write");

        let behind = AttentionReconciliation {
            scope: Scope::RecordsBehindTheBoundary,
            ..reconciliation(&binding, &item, 1)
        };
        assert!(
            reconcile(&scene, &binding, &behind)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "an ended record of the current epoch is named singly"
        );
        let reconciled = reconcile(&scene, &binding, &reconciliation(&binding, &item, 1))
            .expect("the ordinary reconciliation");
        assert_eq!(
            reconciled,
            AttentionWeighing {
                record: Record::Baselined,
                weighed_item_revision: item.revision,
                marked_item_revision: 0,
                ..marked
            },
            "baselined, the mark cleared, the marker kept"
        );
        assert_eq!(reconciled.incomplete_end_starts, 1);
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate
        );

        let acknowledging = AttentionReconciliation {
            acknowledges_incomplete_end: true,
            ..reconciliation(&binding, &item, 1)
        };
        let refused = [
            (
                "no grant",
                AttentionReconciliation {
                    grant: Grant::NotGranted,
                    ..acknowledging.clone()
                },
            ),
            (
                "behind the boundary",
                AttentionReconciliation {
                    scope: Scope::RecordsBehindTheBoundary,
                    ..acknowledging.clone()
                },
            ),
            (
                "an older fence",
                AttentionReconciliation {
                    fenced_item_revision: item.revision - 1,
                    ..acknowledging.clone()
                },
            ),
            (
                "another count",
                AttentionReconciliation {
                    offered_starts: 0,
                    ..acknowledging.clone()
                },
            ),
        ];
        for (case, act) in refused {
            assert!(
                reconcile(&scene, &binding, &act)
                    .as_ref()
                    .is_err_and(machine_refused_through_the_store),
                "{case}: the acknowledgment is refused"
            );
            assert_eq!(
                scene.row(&binding).map(|row| row.weighing),
                Some(reconciled),
                "{case}"
            );
        }
        let acknowledged = reconcile(&scene, &binding, &acknowledging).expect("the acknowledgment");
        assert_eq!(
            acknowledged,
            AttentionWeighing {
                incomplete_end_starts: 0,
                ..reconciled
            }
        );
        assert!(
            reconcile(&scene, &binding, &acknowledging)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "nothing is left to acknowledge"
        );

        // On a record that still stands at the end: baselined and cleared.
        let (other, second) = scene.goal("acknowledged at once").await;
        let other = scene.start_a_turn(&second, &other).await;
        end_turn(&scene, &second, &incomplete_end(other.revision, 0)).expect("the incomplete end");
        let at_once = reconcile(
            &scene,
            &second,
            &AttentionReconciliation {
                acknowledges_incomplete_end: true,
                ..reconciliation(&second, &other, 1)
            },
        )
        .expect("the acknowledging reconciliation");
        assert_eq!(at_once.record, Record::Baselined);
        assert_eq!(at_once.weighed_item_revision, other.revision);
        assert_eq!(at_once.incomplete_end_starts, 0);

        assert_eq!(
            receipts(&scene),
            vec![
                receipt(&binding, item.revision, 1, Record::EndedIncomplete),
                AttentionReconciliationReceipt {
                    acknowledged_incomplete_end_starts: 1,
                    ..receipt(&binding, item.revision, 1, Record::Baselined)
                },
                AttentionReconciliationReceipt {
                    acknowledged_incomplete_end_starts: 1,
                    ..receipt(&second, other.revision, 1, Record::EndedIncomplete)
                },
            ]
        );
    }

    /// AN ORDINARY STOP INSIDE A TURN. The process stops while the turn's
    /// request is in flight. The next process reads the start as
    /// outstanding and starts nothing. When the runtime's receipt says the
    /// input ended without completing after a stage attempt, the end is
    /// recorded: announced to the witness before the ledger writes it and
    /// counted after. From then on, across another restart, the record
    /// reads "ended incomplete" and the goal waits.
    #[tokio::test]
    async fn attention_turn_cut_by_a_stop_is_ended_incomplete_after_the_restart() {
        use attention_dsl::AttentionAttemptVerdict as Attempt;
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("stopped inside its turn").await;
        let item = scene.start_a_turn(&binding, &item).await;

        let scene = scene.reopen();
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::AlreadyStarted
        );
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, NOT_STATED),
            Attempt::DoNotResubmit
        );

        let ended = end_turn(&scene, &binding, &incomplete_end(item.revision, 0))
            .expect("the incomplete end");
        assert_eq!(ended.record, Record::EndedIncomplete);
        assert_eq!(ended.incomplete_end_starts, 1);
        assert!(
            scene
                .witness
                .calls()
                .ends_with("reading intend_resolution resolutions_committed"),
            "{}",
            scene.witness.calls()
        );
        assert_eq!(head_counts(&scene), (1, 1));
        assert_eq!(scene.witness.counts(), (1, 1));

        let scene = scene.reopen();
        assert_eq!(scene.row(&binding).map(|row| row.weighing), Some(ended));
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::EndedIncomplete
        );
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            Attempt::NotThisAttempt
        );
        assert!(!scene.witness.unseated());
    }

    /// A KILL INSIDE A TURN, at two cuts. Killed between the ledger's commit
    /// of the start and the witness's word of it: the record is started,
    /// the next process settles the witness from the ledger's own row,
    /// nothing is handed over again without a stated de-duplication, and
    /// until a receipt names the start nothing is ended. Killed between the
    /// ledger's commit of the end and the witness's count: the end stands,
    /// and the next act settles the count. Either way the record reads
    /// "ended incomplete" and nothing starts.
    #[tokio::test]
    async fn attention_turn_cut_by_a_kill_is_ended_incomplete_once_its_receipt_is_read() {
        use attention_dsl::AttentionAttemptVerdict as Attempt;
        use attention_dsl::AttentionRunTerminal as Terminal;
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("killed at its start").await;
        let item = scene.move_item(&item).await;
        scene.witness.refuse_next("start_committed");
        let unconfirmed = try_decide(&scene, &binding, &item, 0);
        assert!(
            matches!(
                unconfirmed,
                Err(AttentionLedgerError::ContinuityWitness { .. })
            ),
            "{unconfirmed:?}"
        );
        let scene = scene.reopen();
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, NOT_STATED),
            Attempt::DoNotResubmit
        );
        assert!(
            end_refused(
                &scene,
                &binding,
                &AttentionTurnEnd {
                    terminal: Terminal::NoneOnRecord,
                    receipt_names_the_start: false,
                    ..incomplete_end(item.revision, 0)
                }
            ),
            "with no receipt the record stays started"
        );
        assert_eq!(
            scene.row(&binding).expect("row").weighing.record,
            Record::Started
        );
        let ended = end_turn(&scene, &binding, &incomplete_end(item.revision, 0))
            .expect("the incomplete end");
        assert_eq!(ended.record, Record::EndedIncomplete);
        assert_eq!(head_counts(&scene), (1, 1));
        assert_eq!(scene.witness.counts(), (1, 1));
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::EndedIncomplete
        );

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("killed at its end").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene.witness.refuse_next("resolutions_committed");
        let ended =
            end_turn(&scene, &binding, &incomplete_end(item.revision, 0)).expect("the end stands");
        assert_eq!(head_counts(&scene), (1, 1));
        assert_eq!(scene.witness.counts(), (1, 0));
        let scene = scene.reopen();
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::EndedIncomplete
        );
        assert_eq!(scene.witness.counts(), (1, 1));
        assert!(!scene.witness.unseated());
        assert_eq!(scene.row(&binding).map(|row| row.weighing), Some(ended));
    }

    /// A binding that replaces one whose start ended incomplete begins
    /// unresolved whoever made it: the replaced binding's work was started,
    /// so it is never "owed, never started". The replaced row keeps its
    /// state and its marker, and a prune leaves its binding.
    #[tokio::test]
    async fn attention_replacement_over_an_incomplete_end_begins_unresolved_whoever_made_it() {
        use crate::store::AttentionBindingCreator as Creator;
        use attention_dsl::AttentionWeighingRecord as Record;

        for creator in [
            Creator::NotStated,
            Creator::Target,
            Creator::AnotherThanTheTarget,
        ] {
            let scene = Durable::new(true);
            let (item, first) = scene.goal("replaced after an incomplete end").await;
            let item = scene.start_a_turn(&first, &item).await;
            let ended = end_turn(&scene, &first, &incomplete_end(item.revision, 0))
                .expect("the incomplete end");
            let ended_row = scene.row(&first).expect("row");
            assert!(
                super::row_keeps_its_binding(&ended_row, ended_row.epoch),
                "a prune leaves the binding of an ended record"
            );

            let (_, second) = reassign_made_by(scene.store.as_ref(), &item, &first, creator).await;
            assert_eq!(
                scene.row(&second).map(|row| row.weighing),
                Some(unresolved()),
                "made by {creator:?}: the replacement begins unresolved"
            );
            assert_closed_unresolved(&scene, &second, &item);
            assert_eq!(
                scene.row(&first).map(|row| row.weighing),
                Some(ended),
                "made by {creator:?}: the replaced row stays"
            );
            assert_eq!(ended.record, Record::EndedIncomplete);
            assert_eq!(head_counts(&scene), (1, 1));
        }
    }

    /// A declared restore after an incomplete end: the row is of an older
    /// epoch, so nothing is weighed, marked, started or acknowledged on it.
    /// The ordinary reconciliation carries it into the current epoch,
    /// baselined, with the marker kept; only then is the acknowledgment
    /// taken.
    #[tokio::test]
    async fn attention_incomplete_end_behind_a_declared_restore_is_closed_until_reconciled() {
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended, then restored").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let ended = end_turn(&scene, &binding, &incomplete_end(item.revision, 0))
            .expect("the incomplete end");
        let item = scene.move_item(&item).await;
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declaration");

        assert_untrusted(&scene, &binding, &item);
        let acknowledging = AttentionReconciliation {
            acknowledges_incomplete_end: true,
            ..reconciliation(&binding, &item, 1)
        };
        assert!(
            reconcile(&scene, &binding, &acknowledging)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a row of an older epoch takes no acknowledgment"
        );
        assert_eq!(scene.row(&binding).map(|row| row.weighing), Some(ended));

        let reconciled = reconcile(&scene, &binding, &reconciliation(&binding, &item, 1))
            .expect("the ordinary reconciliation carries the row");
        assert_eq!(reconciled.record, Record::Baselined);
        assert_eq!(reconciled.weighed_item_revision, item.revision);
        assert_eq!(reconciled.incomplete_end_starts, 1);
        assert_eq!(scene.row(&binding).expect("row").epoch, 2);

        let acknowledged = reconcile(&scene, &binding, &acknowledging).expect("the acknowledgment");
        assert_eq!(
            acknowledged,
            AttentionWeighing {
                incomplete_end_starts: 0,
                ..reconciled
            }
        );
    }

    /// The record's stored form across builds of this cycle, on a file a
    /// row may discard. A row written before the two members existed reads
    /// them as zero and is weighed as before. The earlier form of the
    /// record, as an earlier build reads a row, refuses a row that carries
    /// the new members or the new state: such a build answers "unreadable
    /// row", which is closed for that binding and never "no record".
    #[tokio::test]
    async fn attention_ledger_row_reads_forward_and_is_closed_to_an_earlier_form() {
        use attention_dsl::AttentionWeighingRecord as Record;

        /// The record as the builds before the two members stored it.
        #[derive(Debug, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct EarlierRecord {
            record: EarlierValue,
            weighed_item_revision: u64,
            bound_claimed_at_utc_ms: u64,
            starts: u64,
            started_claimed_at_utc_ms: u64,
        }
        #[derive(Debug, serde::Deserialize)]
        #[serde(rename_all = "snake_case")]
        #[allow(dead_code)]
        enum EarlierValue {
            NoRecord,
            NeverWeighed,
            Baselined,
            Weighed,
            Started,
            Unresolved,
        }
        fn stored(scene: &Durable, binding: &WorkAttentionBinding) -> serde_json::Value {
            let json: String = scene
                .raw()
                .query_row(
                    "SELECT weighing_json FROM workgraph_attention_weighing WHERE binding_id = ?1",
                    rusqlite::params![binding.binding_id.as_str()],
                    |row| row.get(0),
                )
                .expect("the stored record");
            serde_json::from_str(&json).expect("the stored record is JSON")
        }
        fn without_the_new_members(mut record: serde_json::Value) -> serde_json::Value {
            let members = record.as_object_mut().expect("the record is an object");
            assert!(members.remove("incomplete_end_starts").is_some());
            assert!(members.remove("marked_item_revision").is_some());
            assert!(members.remove("started_over_record").is_some());
            assert!(members.remove("started_over_item_revision").is_some());
            record
        }

        // Forward: a row in the earlier form.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a row in the earlier form").await;
        let before = scene.row(&binding).expect("row");
        let earlier = without_the_new_members(stored(&scene, &binding));
        serde_json::from_value::<EarlierRecord>(earlier.clone())
            .expect("the earlier form reads its own row");
        let written = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = ?1 WHERE binding_id = ?2",
                rusqlite::params![earlier.to_string(), binding.binding_id.as_str()],
            )
            .expect("the earlier row");
        assert_eq!(written, 1);
        assert_eq!(
            scene.row(&binding),
            Some(before),
            "read with both members zero"
        );
        let item = scene.start_a_turn(&binding, &item).await;

        // Back: the earlier form meets a row of this form.
        let started = stored(&scene, &binding);
        assert!(
            serde_json::from_value::<EarlierRecord>(started.clone()).is_err(),
            "the new members alone close the row to the earlier form"
        );
        serde_json::from_value::<EarlierRecord>(without_the_new_members(started))
            .expect("the same record without them is the earlier form");
        let ended = end_turn(&scene, &binding, &incomplete_end(item.revision, 0))
            .expect("the incomplete end");
        assert_eq!(ended.record, Record::EndedIncomplete);
        assert!(
            serde_json::from_value::<EarlierRecord>(without_the_new_members(stored(
                &scene, &binding
            )))
            .is_err(),
            "the new state closes the row to the earlier form"
        );
    }

    /// What an operator's reads show of an incomplete end: the record is
    /// listed among the records that await a reconciliation when it is
    /// named singly, with its state, its count and the machine's verdict,
    /// and is not listed among the records behind a boundary.
    #[tokio::test]
    async fn attention_ended_incomplete_record_is_listed_for_a_named_reconciliation() {
        use attention_dsl::AttentionReconciliationScope as Scope;
        use attention_dsl::AttentionWeighingRecord as Record;
        use attention_dsl::AttentionWeighingVerdict as Verdict;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("listed after an incomplete end").await;
        let item = scene.start_a_turn(&binding, &item).await;
        end_turn(&scene, &binding, &incomplete_end(item.revision, 0)).expect("the incomplete end");
        let listed = |scope| {
            scene
                .store
                .attention_records_awaiting_reconciliation_at(
                    &item.realm_id,
                    &item.namespace,
                    scope,
                    Utc::now(),
                )
                .expect("reading the records that await a reconciliation")
        };

        let named = listed(Scope::NamedRecord);
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].binding_id, binding.binding_id);
        assert_eq!(named[0].record, Record::EndedIncomplete);
        assert_eq!(named[0].starts, 1);
        assert_eq!(named[0].item_revision, item.revision);
        assert_eq!(named[0].verdict, Verdict::EndedIncomplete);
        assert_eq!(listed(Scope::RecordsBehindTheBoundary), Vec::new());

        let item = scene.move_item(&item).await;
        scene.mark(&binding).expect("the mark of another's write");
        let named = listed(Scope::NamedRecord);
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].verdict, Verdict::Owed);
        assert_eq!(named[0].item_revision, item.revision);
    }

    /// The memory store takes the incomplete end as the durable store does:
    /// refused without the receipt's word, recorded as a resolution the
    /// witness is told of before and after, closed until a write by another
    /// is marked, started once under the next count, and its marker cleared
    /// only by the acknowledging act.
    #[tokio::test]
    async fn attention_memory_store_takes_the_incomplete_end_as_the_durable_store_does() {
        use attention_dsl::AttentionWeighingRecord as Record;

        let mut scene = Scene::new("ended incomplete in memory").await;
        scene.mark_at(Utc::now()).await;
        let started_at = scene.item.revision;
        assert_eq!(
            scene.decide_at(started_at, 0, Utc::now()).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let started = scene.weighing().await;
        let end = incomplete_end(started_at, 0);
        let unproven = scene
            .store
            .record_attention_turn_ended(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                &AttentionTurnEnd {
                    receipt_names_the_start: false,
                    ..end
                },
            )
            .await;
        assert!(
            unproven
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "{unproven:?}"
        );
        assert_eq!(scene.weighing().await, started);

        let ended = scene
            .store
            .record_attention_turn_ended(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                &end,
            )
            .await
            .expect("the incomplete end");
        assert_eq!(
            ended,
            AttentionWeighing {
                record: Record::EndedIncomplete,
                incomplete_end_starts: 1,
                ..started
            }
        );
        assert!(
            scene
                .witness
                .calls()
                .ends_with("intend_resolution resolutions_committed"),
            "{}",
            scene.witness.calls()
        );
        assert_eq!(scene.witness.counts(), (1, 1));
        assert_eq!(
            scene.decide_at(started_at, 1, Utc::now()).await,
            AttentionTurnStartDecision::EndedIncomplete
        );

        scene.move_item().await;
        let moved_to = scene.item.revision;
        assert_eq!(
            scene.decide_at(moved_to, 1, Utc::now()).await,
            AttentionTurnStartDecision::EndedIncomplete
        );
        let marked = scene.mark_at(Utc::now()).await;
        assert_eq!(
            marked,
            AttentionWeighing {
                marked_item_revision: moved_to,
                ..ended
            }
        );
        assert_eq!(
            scene.decide_at(moved_to, 1, Utc::now()).await,
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        let weighed = scene
            .complete(moved_to, 1)
            .await
            .expect("the later turn's completion");
        assert_eq!(weighed.record, Record::Weighed);
        assert_eq!(weighed.incomplete_end_starts, 1);

        let acknowledged = scene
            .store
            .reconcile_attention_weighing(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                &AttentionReconciliation {
                    acknowledges_incomplete_end: true,
                    ..reconciliation(&scene.binding, &scene.item, 1)
                },
            )
            .await
            .expect("the acknowledgment");
        assert_eq!(
            acknowledged,
            AttentionWeighing {
                record: Record::Baselined,
                incomplete_end_starts: 0,
                ..weighed
            }
        );
        assert_eq!(
            timeless(scene.store.attention_reconciliations().await),
            vec![AttentionReconciliationReceipt {
                acknowledged_incomplete_end_starts: 1,
                ..receipt(&scene.binding, moved_to, 2, Record::Weighed)
            }]
        );
    }

    /// A MARK THAT DOES NOT SAY WHO WROTE OWES NOTHING. On a record at
    /// "started" and on a record whose start ended incomplete a mark is
    /// taken only when it names a writer other than the binding's own
    /// target, a pursuing member included.
    /// A mark with no attribution is refused there and leaves the record
    /// as it is, so nothing starts after an incomplete end on a caller's
    /// choice of verb. The same mark with the attribution is taken.
    #[tokio::test]
    async fn attention_mark_with_no_attribution_owes_nothing_after_an_incomplete_end() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a write nobody is named for").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");

        // While the start is outstanding.
        let item = scene.move_item(&item).await;
        assert!(
            scene
                .mark_unattributed(&binding)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a mark with no attribution is refused on a started record"
        );
        assert_eq!(scene.row(&binding), Some(started.clone()));

        // After the incomplete end.
        let ended = end_turn(
            &scene,
            &binding,
            &incomplete_end(started.weighing.weighed_item_revision, 0),
        )
        .expect("the incomplete end");
        assert!(
            scene
                .mark_unattributed(&binding)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a mark with no attribution is refused on an ended record"
        );
        assert_eq!(scene.row(&binding).map(|row| row.weighing), Some(ended));
        for offered in 0..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::EndedIncomplete,
                "offered under {offered}"
            );
        }

        // The same mark, saying the write was another's.
        let marked = scene.mark(&binding).expect("the mark of another's write");
        assert_eq!(
            marked,
            AttentionWeighing {
                marked_item_revision: item.revision,
                ..ended
            }
        );
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(another_member()),
            "the row names the member that wrote"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(another_member()),
            "the outstanding start keeps the mark it was made for, and its name"
        );
        for offered in 1..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::AlreadyStarted,
                "a second offer under {offered} starts nothing"
            );
        }
    }

    /// A MARK TAKEN WHILE THE START WAS OUTSTANDING IS CARRIED THROUGH THE
    /// INCOMPLETE END TO EXACTLY ONE START. Another's write is marked while
    /// the turn runs; the run then ends incomplete. The mark stands, so one
    /// turn starts under the next count with no further write. A second
    /// offer, under the same count or the next, starts nothing; after that
    /// turn's completion nothing is owed and the mark is gone.
    #[tokio::test]
    async fn attention_mark_taken_while_started_is_carried_through_the_end_to_one_start() {
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("another's write during the turn").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started_at = item.revision;
        let item = scene.move_item(&item).await;
        let marked = scene.mark(&binding).expect("the mark of another's write");
        assert_eq!(marked.record, Record::Started);
        assert_eq!(marked.marked_item_revision, item.revision);

        let ended =
            end_turn(&scene, &binding, &incomplete_end(started_at, 0)).expect("the incomplete end");
        assert_eq!(
            ended,
            AttentionWeighing {
                record: Record::EndedIncomplete,
                incomplete_end_starts: 1,
                ..marked
            },
            "the end keeps the mark"
        );

        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        for offered in 1..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::AlreadyStarted,
                "a second offer under {offered} starts nothing"
            );
        }
        let weighed = scene
            .complete(&binding, item.revision, 1)
            .expect("the later turn's completion");
        assert_eq!(weighed.record, Record::Weighed);
        assert_eq!(weighed.marked_item_revision, 0);
        assert_eq!(weighed.incomplete_end_starts, 1);
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::UpToDate
        );
        assert_eq!(head_counts(&scene), (2, 2));
    }

    /// A MARK THAT NAMES THE BINDING'S OWN TARGET OWES NOTHING. The mark
    /// names a writer, and the writer it names is the member the binding
    /// pursues for. The ledger holds that key and compares: the machine is
    /// told the writer is the target and takes no mark, while the start is
    /// outstanding and after it ended incomplete. The record stays closed
    /// and names nobody.
    #[tokio::test]
    async fn attention_mark_naming_the_bindings_own_target_owes_nothing() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("the pursuer's own write").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        let own = AttentionWriteAttribution::AnotherThanAPursuer {
            writer: AttentionWriter::Member(binding.target.owner_key().expect("target key")),
        };

        let item = scene.move_item(&item).await;
        assert!(
            scene
                .mark_written_by(&binding, own.clone())
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a mark naming the target is refused on a started record"
        );
        assert_eq!(scene.row(&binding), Some(started.clone()));

        let ended = end_turn(
            &scene,
            &binding,
            &incomplete_end(started.weighing.weighed_item_revision, 0),
        )
        .expect("the incomplete end");
        assert!(
            scene
                .mark_written_by(&binding, own)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a mark naming the target is refused on an ended record"
        );
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing, ended);
        assert_eq!(row.marked_by, None);
        for offered in 0..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::EndedIncomplete,
                "offered under {offered}"
            );
        }
    }

    /// THE HOST OPERATOR'S WRITE OWES ONE TURN, ONCE, AND THE ROW NAMES THE
    /// OPERATOR. After an incomplete end a mark that names the host's
    /// operator is taken: the row keeps the principal beside the marked
    /// revision, one turn starts under the next count, the outstanding
    /// start keeps the mark it was made for and its name, and a second
    /// offer under either count starts nothing.
    #[tokio::test]
    async fn attention_mark_naming_the_host_operator_owes_one_turn_once() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("the operator's write").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let ended = end_turn(&scene, &binding, &incomplete_end(item.revision, 0)).expect("the end");
        let item = scene.move_item(&item).await;

        let operator = AttentionWriter::HostOperator {
            principal: "operator".to_string(),
        };
        let marked = scene
            .mark_written_by(
                &binding,
                AttentionWriteAttribution::AnotherThanAPursuer {
                    writer: operator.clone(),
                },
            )
            .expect("the mark of the operator's write");
        assert_eq!(
            marked,
            AttentionWeighing {
                marked_item_revision: item.revision,
                ..ended
            }
        );
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(operator.clone()),
            "the row names the operator"
        );

        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing.marked_item_revision, item.revision);
        assert_eq!(
            row.marked_by,
            Some(operator),
            "the outstanding start keeps the mark it was made for, and its name"
        );
        for offered in 1..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::AlreadyStarted,
                "a second offer under {offered} starts nothing"
            );
        }
        assert_eq!(head_counts(&scene), (2, 1));
    }

    /// THE NAME IS KEPT WITH THE MARK IT WAS WRITTEN WITH. A named member's
    /// mark is stored with its name; a later mark at a higher revision by
    /// the operator replaces the name with the revision; the store's file,
    /// opened again, reads the same name; and an incomplete end keeps both.
    #[tokio::test]
    async fn attention_mark_writer_name_follows_the_marked_revision() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("two named writers").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started_at = item.revision;

        let item = scene.move_item(&item).await;
        scene.mark(&binding).expect("the member's mark");
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(another_member())
        );

        let item = scene.move_item(&item).await;
        let operator = AttentionWriter::HostOperator {
            principal: "operator".to_string(),
        };
        let marked = scene
            .mark_written_by(
                &binding,
                AttentionWriteAttribution::AnotherThanAPursuer {
                    writer: operator.clone(),
                },
            )
            .expect("the operator's mark");
        assert_eq!(marked.marked_item_revision, item.revision);
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(operator.clone())
        );

        let scene = scene.reopen();
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(operator.clone()),
            "the name is read back from the file"
        );
        end_turn(&scene, &binding, &incomplete_end(started_at, 0)).expect("the incomplete end");
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing.marked_item_revision, item.revision);
        assert_eq!(
            row.marked_by,
            Some(operator),
            "the end keeps the mark and its name"
        );
    }

    /// A store file as a host that ran this crate before the ledger's
    /// version 2 left it, byte for byte: written by that build's own store,
    /// never by hand. Its ledger is of version 1 and holds four bindings: a
    /// start left outstanding, a turn that completed, a start that was
    /// reconciled (with its receipt) and a goal nobody touched.
    const LEDGER_FILE_OF_VERSION_1: &[u8] =
        include_bytes!("../../tests/data/attention_weighing_ledger_v1/workgraph.sqlite");

    /// A STORE FILE OF THE LEDGER'S VERSION 1 IS MIGRATED ONCE, AT THE HOST'S
    /// START, AND RECONCILES. Over a copy of a real version 1 file: before
    /// any start this binary neither reads nor writes the ledger and says
    /// that it is of an earlier version; the start of a host that opted in
    /// migrates it to version 2 and is taken; the rows read as they were
    /// written, with no marker, no mark and no writer; the receipt written
    /// by the earlier build reads with nothing acknowledged; the start that
    /// build left outstanding reconciles, and its receipt is written into
    /// the migrated table; the next start only reads.
    #[tokio::test]
    async fn attention_ledger_file_of_version_1_is_migrated_at_the_host_start_and_reconciles() {
        use crate::store::AttentionLedgerHostStartOutcome as Outcome;
        use attention_dsl::AttentionWeighingRecord as Record;

        const OUTSTANDING: &str = "attention_01a22897-f52c-77c8-a028-985f30ec87a7";
        const RECONCILED: &str = "attention_01a22897-f592-70a1-a4b6-6740d033bf29";

        fn ledger_version(scene: &Durable) -> i64 {
            scene
                .raw()
                .query_row(
                    "SELECT version FROM meerkat_schema
                      WHERE domain = 'workgraph-attention-weighing'",
                    [],
                    |row| row.get(0),
                )
                .expect("the ledger's version")
        }

        let dir = tempfile::tempdir().expect("temporary directory");
        std::fs::write(Durable::path(&dir), LEDGER_FILE_OF_VERSION_1).expect("the copy");
        let witness = Arc::new(KeptWitness::default());
        let scene = Durable::over(dir, witness.clone());
        assert_eq!(ledger_version(&scene), 1);

        // The witness lives outside the file: it is seated as the host that
        // wrote the file left it, on the head the file holds.
        let (store_identity, epoch, committed_starts, committed_resolutions, enrolled): (
            String,
            i64,
            i64,
            i64,
            bool,
        ) = scene
            .raw()
            .query_row(
                "SELECT store_identity, epoch, committed_starts, committed_resolutions, enrolled
                   FROM workgraph_attention_weighing_head WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .expect("the head");
        let head = AttentionLedgerHeadFacts {
            store_identity,
            epoch: u64::try_from(epoch).expect("epoch"),
            committed_starts: u64::try_from(committed_starts).expect("starts"),
            committed_resolutions: u64::try_from(committed_resolutions).expect("resolutions"),
            enrolled,
        };
        assert_eq!((head.committed_starts, head.committed_resolutions), (3, 2));
        assert!(head.enrolled);
        witness.seat_on(&head);

        let binding = scene
            .service
            .attention_binding(AttentionBindingRequest {
                binding_id: OUTSTANDING.parse().expect("a binding id"),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the binding the earlier build left started")
            .attention;

        // Before a host's start: neither read nor written.
        let mark = scene.mark(&binding);
        assert!(
            matches!(
                mark,
                Err(AttentionLedgerError::EarlierLedgerVersion { version: 1 })
            ),
            "{mark:?}"
        );
        assert_eq!(ledger_version(&scene), 1);

        // The start of a host that opted in migrates the ledger, once.
        let start = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(matches!(start, Ok(Outcome::Taken)), "{start:?}");
        assert_eq!(ledger_version(&scene), 2);

        let row = scene
            .row(&binding)
            .expect("the row the earlier build wrote");
        assert_eq!(
            row.weighing,
            AttentionWeighing {
                record: Record::Started,
                weighed_item_revision: 2,
                starts: 1,
                ..Default::default()
            }
        );
        assert_eq!(row.marked_by, None);
        let earlier = receipts(&scene);
        assert_eq!(earlier.len(), 1);
        assert_eq!(earlier[0].binding_id, RECONCILED);
        assert_eq!(earlier[0].reconciled_from, Record::Started);
        assert_eq!(earlier[0].acknowledged_incomplete_end_starts, 0);

        // The start the earlier build left outstanding reconciles.
        let item = scene
            .service
            .get(None, None, binding.work_ref.item_id.clone())
            .await
            .expect("the item");
        let reconciled = reconcile(&scene, &binding, &reconciliation(&binding, &item, 1))
            .expect("the reconciliation on the migrated ledger");
        assert_eq!(reconciled.record, Record::Baselined);
        assert_eq!(reconciled.weighed_item_revision, item.revision);
        let after = receipts(&scene);
        assert_eq!(after.len(), 2);
        assert_eq!(
            after[1],
            receipt(&binding, item.revision, 1, Record::Started)
        );
        assert_eq!(head_counts(&scene), (3, 3));

        // The next start only reads: the version stays, and it is taken.
        let scene = scene.reopen();
        let again = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(matches!(again, Ok(Outcome::Taken)), "{again:?}");
        assert_eq!(ledger_version(&scene), 2);
    }

    /// A RECEIPT KEEPS THE TIME OF ITS ACT. The durable store's receipt
    /// holds the clock reading the reconciliation was made with and reads
    /// it back from the file, across a reopen; the memory store's receipt
    /// holds the store's clock at the act.
    #[tokio::test]
    async fn attention_reconciliation_receipt_keeps_the_time_of_its_act() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a receipt with its time").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let at = Utc::now() + Duration::seconds(7);
        scene
            .store
            .reconcile_attention_weighing_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                &reconciliation(&binding, &item, 1),
                at,
            )
            .expect("the reconciliation");
        let stored = scene
            .store
            .attention_reconciliations()
            .expect("the receipts' read");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].at, at, "the act's time, read back from the file");
        let scene = scene.reopen();
        let stored = scene
            .store
            .attention_reconciliations()
            .expect("the receipts' read");
        assert_eq!(stored[0].at, at, "and after a reopen");

        let scene = Scene::new("a receipt with its time in memory").await;
        let now = Utc::now();
        scene.mark_at(now).await;
        assert_eq!(
            scene.decide_at(scene.item.revision, 0, now).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let before = Utc::now();
        scene
            .store
            .reconcile_attention_weighing(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                &reconciliation(&scene.binding, &scene.item, 1),
            )
            .await
            .expect("the reconciliation");
        let after = Utc::now();
        let stored = scene.store.attention_reconciliations().await;
        assert_eq!(stored.len(), 1);
        assert!(
            before <= stored[0].at && stored[0].at <= after,
            "the store's clock at the act: {before} <= {} <= {after}",
            stored[0].at
        );
    }

    /// A STOPPED BINDING. The goal is closed while its turn runs: the
    /// binding stops with its record started, and it takes no incomplete
    /// end; the record stays started and is the operator's. A binding
    /// stopped after its end was recorded keeps the marker, and the
    /// acknowledgment is taken on it.
    #[tokio::test]
    async fn attention_incomplete_end_and_acknowledgment_on_a_stopped_binding() {
        use attention_dsl::AttentionWeighingRecord as Record;

        async fn close(
            scene: &Durable,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
        ) -> (WorkItem, WorkAttentionBinding) {
            let closed = scene
                .service
                .goal_request_close(crate::GoalRequestCloseRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    status: crate::GoalTerminalStatus::Completed,
                })
                .await
                .expect("close the goal");
            assert_eq!(closed.attention.status, crate::WorkAttentionStatus::Stopped);
            (closed.item, closed.attention)
        }

        // Stopped while its turn runs.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("closed while its turn runs").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started_at = item.revision;
        let (_, stopped) = close(&scene, &binding, &item).await;
        let started = scene.row(&stopped).expect("row");
        assert_eq!(started.weighing.record, Record::Started);
        assert!(
            end_refused(&scene, &stopped, &incomplete_end(started_at, 0)),
            "a stopped binding: the end is refused"
        );
        assert_eq!(scene.row(&stopped), Some(started));

        // Stopped after its end was recorded.
        let (item, binding) = scene.goal("closed after its turn ended incomplete").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let ended = end_turn(&scene, &binding, &incomplete_end(item.revision, 0)).expect("the end");
        let (item, stopped) = close(&scene, &binding, &item).await;
        assert_eq!(scene.row(&stopped).map(|row| row.weighing), Some(ended));
        let acknowledged = reconcile(&scene, &stopped, &acknowledgment(&stopped, &item, 1))
            .expect("the acknowledgment on a stopped binding");
        assert_eq!(acknowledged.record, Record::Baselined);
        assert_eq!(acknowledged.weighed_item_revision, item.revision);
        assert_eq!(acknowledged.incomplete_end_starts, 0);
    }

    /// The binding as it is stored now.
    async fn binding_now(scene: &Durable, binding: &WorkAttentionBinding) -> WorkAttentionBinding {
        scene
            .service
            .attention_binding(AttentionBindingRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the binding")
            .attention
    }

    async fn pause(scene: &Durable, binding: &WorkAttentionBinding) -> WorkAttentionBinding {
        scene
            .service
            .pause_attention(AttentionPauseRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: binding.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause");
        binding_now(scene, binding).await
    }

    /// The act that acknowledges the incomplete end of the start counted
    /// `starts`, fenced by `item`'s revision.
    fn acknowledgment(
        binding: &WorkAttentionBinding,
        item: &WorkItem,
        starts: u64,
    ) -> AttentionReconciliation {
        AttentionReconciliation {
            acknowledges_incomplete_end: true,
            ..reconciliation(binding, item, starts)
        }
    }

    fn withdraw(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        item_revision: u64,
        offered_starts: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        scene.store.withdraw_attention_turn_start(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
            item_revision,
            offered_starts,
        )
    }

    /// The end of a run that staged no request, by the receipt's own word.
    fn never_staged_end(item_revision: u64, offered_starts: u64) -> AttentionTurnEnd {
        AttentionTurnEnd {
            stage_attempts: 0,
            ..incomplete_end(item_revision, offered_starts)
        }
    }

    /// Bring a record to where an ordinary reconciliation leaves it after
    /// an incomplete end: a turn starts and ends incomplete, the item moves
    /// (a write made before the baseline), and the ordinary act baselines
    /// the record at the item's revision with the marker standing. Returns
    /// the item and the record.
    async fn reconciled_with_the_marker(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        item: &WorkItem,
    ) -> (WorkItem, AttentionWeighing) {
        let item = scene.start_a_turn(binding, item).await;
        end_turn(scene, binding, &incomplete_end(item.revision, 0)).expect("the incomplete end");
        let item = scene.move_item(&item).await;
        let reconciled = reconcile(scene, binding, &reconciliation(binding, &item, 1))
            .expect("the ordinary reconciliation");
        assert_eq!(
            reconciled.record,
            attention_dsl::AttentionWeighingRecord::Baselined
        );
        assert_eq!(reconciled.weighed_item_revision, item.revision);
        assert_eq!(reconciled.incomplete_end_starts, 1);
        (item, reconciled)
    }

    /// Bring a record to the one later start after an incomplete end: a
    /// turn starts and ends incomplete, the item moves, a named member's
    /// write is marked, and one turn starts under the next count. Returns
    /// the item as it stands (the later start's revision) and the record
    /// as it stood with the mark, before that start.
    async fn later_start_after_an_incomplete_end(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        item: &WorkItem,
    ) -> (WorkItem, AttentionWeighing) {
        let item = scene.start_a_turn(binding, item).await;
        end_turn(scene, binding, &incomplete_end(item.revision, 0)).expect("the incomplete end");
        let item = scene.move_item(&item).await;
        let marked = scene.mark(binding).expect("the named mark");
        assert_eq!(
            scene.decide(binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        (item, marked)
    }

    /// AN ORDINARY RECONCILIATION IS NO PERMISSION TO START. After an
    /// incomplete end the ordinary reconciliation baselines the record and
    /// keeps the end's marker. While the marker stands, a write made
    /// before the baseline owes nothing, a later write nobody is named for
    /// owes nothing under any count, and so does a later write that names
    /// the binding's own target: the record answers as an incomplete end
    /// does and nothing is written. A later write by a named other member
    /// owes one turn, once: the row names the member, the start is made
    /// under the next count, keeps the marker and the mark it was made
    /// for, and a second offer starts nothing.
    #[tokio::test]
    async fn attention_reconciled_record_with_the_marker_opens_only_for_a_named_write() {
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("reconciled, the end not acknowledged").await;
        let (item, reconciled) = reconciled_with_the_marker(&scene, &binding, &item).await;

        // A write made before the baseline: nothing is owed, and a mark at
        // the baseline is refused, named or not.
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate
        );
        for mark in [scene.mark(&binding), scene.mark_unattributed(&binding)] {
            assert!(
                mark.as_ref().is_err_and(machine_refused_through_the_store),
                "a mark at the baseline is refused, got {mark:?}"
            );
        }
        assert_eq!(
            scene.row(&binding).map(|row| row.weighing),
            Some(reconciled)
        );

        // A later write nobody is named for, and one that names the
        // binding's own target: closed.
        let item = scene.move_item(&item).await;
        let own = AttentionWriteAttribution::AnotherThanAPursuer {
            writer: AttentionWriter::Member(binding.target.owner_key().expect("target key")),
        };
        for mark in [
            scene.mark_unattributed(&binding),
            scene.mark_written_by(&binding, own),
        ] {
            assert!(
                mark.as_ref().is_err_and(machine_refused_through_the_store),
                "a mark that names no other writer is refused, got {mark:?}"
            );
        }
        for offered in 0..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::EndedIncomplete,
                "offered under {offered}"
            );
        }
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing, reconciled, "nothing was written");
        assert_eq!(row.marked_by, None);

        // A later write by a named other member: one turn, once.
        let marked = scene.mark(&binding).expect("the named mark");
        assert_eq!(
            marked,
            AttentionWeighing {
                marked_item_revision: item.revision,
                ..reconciled
            }
        );
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(another_member())
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        for offered in 1..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::AlreadyStarted,
                "a second offer under {offered} starts nothing"
            );
        }
        let row = scene.row(&binding).expect("row");
        assert_eq!(
            row.weighing,
            AttentionWeighing {
                record: Record::Started,
                weighed_item_revision: item.revision,
                starts: 2,
                started_over_record: Record::Baselined,
                started_over_item_revision: reconciled.weighed_item_revision,
                ..marked
            },
            "the start keeps the marker and the mark it was made for"
        );
        assert_eq!(
            row.marked_by,
            Some(another_member()),
            "the row names the writer the outstanding start was made for"
        );
        assert_eq!(head_counts(&scene), (2, 2));
    }

    /// THE ACKNOWLEDGMENT REPLAYS NOTHING AND REMOVES NOTHING THAT IS OWED.
    /// A record reconciled with the marker standing is closed for a later
    /// write nobody is named for. The operator's acknowledgment clears the
    /// marker and settles the record at the item's revision: that write
    /// owes no turn after it either. Only a write made after the
    /// acknowledgment owes one, by the ordinary rule, with no mark at all.
    /// A named write that is marked when the acknowledgment is taken was
    /// owed before it and stays owed: the mark and its writer's name are
    /// kept, exactly one turn starts for it by the ordinary rule, the
    /// start clears the mark, and nothing is owed for it a second time.
    /// The same on a record that still stands at the incomplete end. The
    /// receipts say which act acknowledged.
    #[tokio::test]
    async fn attention_acknowledged_incomplete_end_replays_nothing_and_keeps_a_named_mark() {
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("acknowledged after a reconciliation").await;
        let (item, reconciled) = reconciled_with_the_marker(&scene, &binding, &item).await;
        let baseline = item.revision;
        let item = scene.move_item(&item).await;
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::EndedIncomplete
        );

        let acknowledged = reconcile(&scene, &binding, &acknowledgment(&binding, &item, 1))
            .expect("the acknowledgment");
        assert_eq!(
            acknowledged,
            AttentionWeighing {
                weighed_item_revision: item.revision,
                incomplete_end_starts: 0,
                ..reconciled
            },
            "the marker is cleared and the record stands at the item's revision"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate,
            "the write made before the acknowledgment owes nothing"
        );
        let later = scene.move_item(&item).await;
        assert_eq!(
            scene.decide(&binding, &later, 1),
            AttentionTurnStartDecision::Started { starts: 2 },
            "a write made after it owes a turn by the ordinary rule"
        );

        // A named mark standing on a record that moved on.
        let (other, second) = scene.goal("acknowledged over a named mark").await;
        let (other, _) = reconciled_with_the_marker(&scene, &second, &other).await;
        let second_baseline = other.revision;
        let other = scene.move_item(&other).await;
        let marked = scene.mark(&second).expect("the named mark");
        let kept = reconcile(&scene, &second, &acknowledgment(&second, &other, 1))
            .expect("the acknowledgment over a mark");
        assert_eq!(
            kept,
            AttentionWeighing {
                incomplete_end_starts: 0,
                ..marked
            },
            "the marker is cleared; the mark stays"
        );
        assert_eq!(
            scene.row(&second).expect("row").marked_by,
            Some(another_member()),
            "with its writer's name"
        );
        assert_eq!(
            scene.decide(&second, &other, 1),
            AttentionTurnStartDecision::Started { starts: 2 },
            "the marked write owes its one turn, by the ordinary rule"
        );
        let row = scene.row(&second).expect("row");
        assert_eq!(
            row.weighing.marked_item_revision, 0,
            "the start clears the mark"
        );
        assert_eq!(row.marked_by, None);
        assert_eq!(
            scene.decide(&second, &other, 2),
            AttentionTurnStartDecision::AlreadyStarted
        );
        scene
            .complete(&second, other.revision, 1)
            .expect("the turn's completion");
        assert_eq!(
            scene.decide(&second, &other, 2),
            AttentionTurnStartDecision::UpToDate,
            "nothing is owed for that write a second time"
        );

        // A named mark standing on a record still at the incomplete end.
        let (third_item, third) = scene
            .goal("acknowledged at the end over a named mark")
            .await;
        let third_item = scene.start_a_turn(&third, &third_item).await;
        end_turn(&scene, &third, &incomplete_end(third_item.revision, 0))
            .expect("the incomplete end");
        let third_item = scene.move_item(&third_item).await;
        let marked = scene.mark(&third).expect("the named mark");
        let kept = reconcile(&scene, &third, &acknowledgment(&third, &third_item, 1))
            .expect("the acknowledgment at the end over a mark");
        assert_eq!(
            kept,
            AttentionWeighing {
                record: Record::Baselined,
                incomplete_end_starts: 0,
                ..marked
            },
            "baselined at the ended start's revision, the mark kept"
        );
        assert_eq!(
            scene.row(&third).expect("row").marked_by,
            Some(another_member())
        );
        assert_eq!(
            scene.decide(&third, &third_item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        assert_eq!(
            scene.decide(&third, &third_item, 2),
            AttentionTurnStartDecision::AlreadyStarted
        );

        // The receipts: an ordinary reconciliation and an acknowledgment
        // with no mark kept none; an acknowledgment taken over a named mark
        // names the marked revision it kept, on a record that moved on and
        // on one still at the end. The fact is the receipt's own: it reads
        // the same after the owed turn started and the row's mark was
        // spent, and after a reopen of the file.
        let expected = vec![
            receipt(&binding, baseline, 1, Record::EndedIncomplete),
            AttentionReconciliationReceipt {
                acknowledged_incomplete_end_starts: 1,
                ..receipt(&binding, item.revision, 1, Record::Baselined)
            },
            receipt(&second, second_baseline, 1, Record::EndedIncomplete),
            AttentionReconciliationReceipt {
                acknowledged_incomplete_end_starts: 1,
                kept_marked_item_revision: other.revision,
                ..receipt(&second, other.revision, 1, Record::Baselined)
            },
            AttentionReconciliationReceipt {
                acknowledged_incomplete_end_starts: 1,
                kept_marked_item_revision: third_item.revision,
                ..receipt(&third, third_item.revision, 1, Record::EndedIncomplete)
            },
        ];
        assert_eq!(receipts(&scene), expected);
        assert_eq!(
            scene
                .row(&third)
                .expect("row")
                .weighing
                .marked_item_revision,
            0,
            "the row's mark is spent"
        );
        let scene = scene.reopen();
        assert_eq!(receipts(&scene), expected, "read back from the file");
    }

    /// A RECEIPT NAMES THE MARKED WRITE ITS ACKNOWLEDGMENT KEPT, IN MEMORY
    /// TOO. The memory store's receipt of an acknowledgment taken with no
    /// mark keeps none and the record is baselined at the item's revision;
    /// taken over a named mark it names the marked revision, the record
    /// stays at the ended start's revision, and the receipt reads the same
    /// after the owed turn started.
    #[tokio::test]
    async fn attention_receipt_names_the_marked_write_an_acknowledgment_kept_in_memory() {
        use attention_dsl::AttentionWeighingRecord as Record;

        for named_write in [false, true] {
            let mut scene = Scene::new("an acknowledgment's receipt in memory").await;
            let now = Utc::now();
            scene.mark_at(now).await;
            assert_eq!(
                scene.decide_at(scene.item.revision, 0, now).await,
                AttentionTurnStartDecision::Started { starts: 1 }
            );
            let started_at = scene.item.revision;
            scene
                .store
                .record_attention_turn_ended(
                    &scene.item.realm_id,
                    &scene.item.namespace,
                    &scene.binding.binding_id,
                    &incomplete_end(started_at, 0),
                )
                .await
                .expect("the incomplete end");
            scene.move_item().await;
            let kept = if named_write {
                scene.mark_at(Utc::now()).await.marked_item_revision
            } else {
                0
            };
            assert_eq!(kept != 0, named_write);
            let acknowledged = scene
                .store
                .reconcile_attention_weighing(
                    &scene.item.realm_id,
                    &scene.item.namespace,
                    &scene.binding.binding_id,
                    &acknowledgment(&scene.binding, &scene.item, 1),
                )
                .await
                .expect("the acknowledgment");
            assert_eq!(acknowledged.record, Record::Baselined);
            assert_eq!(acknowledged.incomplete_end_starts, 0);
            assert_eq!(acknowledged.marked_item_revision, kept);
            assert_eq!(
                acknowledged.weighed_item_revision,
                if named_write {
                    started_at
                } else {
                    scene.item.revision
                }
            );
            let expected = vec![AttentionReconciliationReceipt {
                acknowledged_incomplete_end_starts: 1,
                kept_marked_item_revision: kept,
                ..receipt(
                    &scene.binding,
                    scene.item.revision,
                    1,
                    Record::EndedIncomplete,
                )
            }];
            assert_eq!(
                timeless(scene.store.attention_reconciliations().await),
                expected,
                "named write: {named_write}"
            );
            if named_write {
                assert_eq!(
                    scene.decide_at(scene.item.revision, 1, Utc::now()).await,
                    AttentionTurnStartDecision::Started { starts: 2 },
                    "the kept mark owes its one turn"
                );
                assert_eq!(
                    timeless(scene.store.attention_reconciliations().await),
                    expected,
                    "the receipt reads the same after the owed turn started"
                );
            }
        }
    }

    /// A FAILED COMMIT CALL ANSWERS THAT WHETHER IT COMMITTED IS NOT KNOWN. The
    /// ledger never folds a failed commit call into the store failure that
    /// wrote nothing: the call can fail before the write is durable and
    /// after it, and its caller cannot tell which. The row fails the commit
    /// call of a start both ways, through the ledger's own seam at that
    /// call (the storage engine is not made to fail). The answer is the
    /// same variant both times; the record read again tells which it was;
    /// the witness settles the intent it was left with against what the
    /// ledger holds; and one turn is started in each case, never two. The
    /// declared restore's commit call answers the same variant and raises
    /// no epoch.
    #[tokio::test]
    async fn attention_failed_commit_call_answers_that_whether_it_committed_is_not_known() {
        use attention_dsl::AttentionWeighingRecord as Record;

        use super::{
            ForcedCommitFailure, fail_the_next_ledger_commit_call as fail_the_next_commit_call,
            forced_ledger_commit_failure_is_spent as seam_is_spent,
        };
        fn try_start(
            scene: &Durable,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
        ) -> Result<AttentionTurnStartDecision, AttentionLedgerError> {
            scene.store.decide_attention_turn_start_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                AttentionTurnStartOffer {
                    expected_binding_revision: binding.machine_state.revision,
                    projected_item_revision: item.revision,
                    offered_starts: 0,
                    turn_starts_enabled: true,
                    handover_target: TARGET.to_string(),
                },
                Utc::now(),
            )
        }

        let scene = Durable::new(true);

        // The call fails and nothing was committed.
        let (item, binding) = scene
            .goal("a commit call that fails before it commits")
            .await;
        let item = scene.move_item(&item).await;
        scene.mark(&binding).expect("mark");
        let owed = scene.row(&binding).expect("row");
        fail_the_next_commit_call(ForcedCommitFailure::BeforeItCommits);
        let failed = try_start(&scene, &binding, &item);
        assert!(
            matches!(failed, Err(AttentionLedgerError::CommitNotKnown { .. })),
            "{failed:?}"
        );
        assert!(
            seam_is_spent(),
            "the start's own commit call was the one failed"
        );
        assert_eq!(
            scene.row(&binding),
            Some(owed),
            "read again: nothing was written"
        );
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::Started { starts: 1 },
            "the turn is still owed and starts once"
        );

        // The transaction is committed and the call still fails.
        let (item, binding) = scene
            .goal("a commit call that fails after it committed")
            .await;
        let item = scene.move_item(&item).await;
        scene.mark(&binding).expect("mark");
        fail_the_next_commit_call(ForcedCommitFailure::AfterItCommitted);
        let failed = try_start(&scene, &binding, &item);
        assert!(
            matches!(failed, Err(AttentionLedgerError::CommitNotKnown { .. })),
            "{failed:?}"
        );
        assert!(seam_is_spent());
        let started = scene.row(&binding).expect("row").weighing;
        assert_eq!(
            (started.record, started.starts),
            (Record::Started, 1),
            "read again: the start was written"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::AlreadyStarted,
            "no second start is made for it"
        );
        assert_eq!(scene.row(&binding).expect("row").weighing, started);

        // The declared restore's commit call.
        let head = scene.store.attention_ledger_head().expect("the head");
        fail_the_next_commit_call(ForcedCommitFailure::BeforeItCommits);
        let restored = scene.store.declare_attention_weighing_restored();
        assert!(
            matches!(restored, Err(AttentionLedgerError::CommitNotKnown { .. })),
            "{restored:?}"
        );
        assert!(seam_is_spent());
        assert_eq!(
            scene.store.attention_ledger_head().expect("the head").epoch,
            head.epoch,
            "read again: no epoch was raised"
        );
    }

    /// THE CREATING ENTRIES ANSWER IT TOO. A commit call whose result is not
    /// known is a typed fact at every commit call of the ledger, not at the
    /// weighing acts alone. The creation, the creation for a host that
    /// opted in (its enrolled head and its closed head over earlier rows)
    /// and a host's start each answer their own typed "not known" for a
    /// failed commit call, never a store failure; the head read again tells
    /// which it was; and the next call finds what the failed one left, or
    /// makes it. The commit call is failed through the ledger's own seam.
    #[tokio::test]
    async fn attention_ledger_creation_answers_a_failed_commit_call_as_not_known() {
        use super::super::AttentionLedgerHostStartOutcome as Outcome;
        use super::{
            ForcedCommitFailure, fail_the_next_ledger_commit_call as fail_the_next_commit_call,
            forced_ledger_commit_failure_is_spent as seam_is_spent,
        };

        // The creation: not committed, then made by the next call.
        let scene = Durable::new(false);
        fail_the_next_commit_call(ForcedCommitFailure::BeforeItCommits);
        let failed = scene.store.ensure_attention_weighing_ledger();
        assert!(
            matches!(failed, Err(AttentionLedgerError::CommitNotKnown { .. })),
            "{failed:?}"
        );
        assert!(
            seam_is_spent(),
            "the creation's own commit call was the one failed"
        );
        let head = scene.store.attention_ledger_head();
        assert!(
            matches!(head, Err(AttentionLedgerError::NoLedger)),
            "read again: no ledger was created, got {head:?}"
        );
        let created = scene.store.ensure_attention_weighing_ledger();
        assert!(
            matches!(created, Ok(AttentionLedgerCreation::CreatedEnrolled)),
            "{created:?}"
        );

        // The creation: committed, and the call still fails.
        let scene = Durable::new(false);
        fail_the_next_commit_call(ForcedCommitFailure::AfterItCommitted);
        let failed = scene.store.ensure_attention_weighing_ledger();
        assert!(
            matches!(failed, Err(AttentionLedgerError::CommitNotKnown { .. })),
            "{failed:?}"
        );
        assert!(seam_is_spent());
        let head = scene
            .store
            .attention_ledger_head()
            .expect("read again: the head");
        assert_eq!((head.epoch, head.enrolled), (1, true));
        let again = scene.store.ensure_attention_weighing_ledger();
        assert!(
            matches!(again, Ok(AttentionLedgerCreation::Existed)),
            "{again:?}"
        );

        // The creation for a host that opted in, its enrolled head.
        let scene = Durable::new(false);
        fail_the_next_commit_call(ForcedCommitFailure::AfterItCommitted);
        let failed = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(
                failed,
                Err(AttentionLedgerNotEnrolled::CommitNotKnown { .. })
            ),
            "{failed:?}"
        );
        assert!(seam_is_spent());
        let head = scene
            .store
            .attention_ledger_head()
            .expect("read again: the head");
        assert_eq!((head.epoch, head.enrolled), (1, true));
        let again = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(again, Ok(AttentionEnrolledLedger::Existed)),
            "{again:?}"
        );

        // A host's start over a file with no ledger: the same typed answer,
        // and the next start is taken.
        let scene = Durable::new(false);
        fail_the_next_commit_call(ForcedCommitFailure::BeforeItCommits);
        let failed = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(
            matches!(
                failed,
                Err(AttentionLedgerNotEnrolled::CommitNotKnown { .. })
            ),
            "{failed:?}"
        );
        assert!(seam_is_spent());
        assert!(matches!(
            scene.store.attention_ledger_head(),
            Err(AttentionLedgerError::NoLedger)
        ));
        let next = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(matches!(next, Ok(Outcome::Taken)), "{next:?}");

        // The closed head over the rows of an earlier ledger whose head was
        // lost: not committed, then created closed by the next call.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its head lost, the commit call failed").await;
        scene.start_a_turn(&binding, &item).await;
        scene
            .raw()
            .execute("DELETE FROM workgraph_attention_weighing_head", [])
            .expect("the head removed");
        let scene = scene.reopen();
        fail_the_next_commit_call(ForcedCommitFailure::BeforeItCommits);
        let failed = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(
                failed,
                Err(AttentionLedgerNotEnrolled::CommitNotKnown { .. })
            ),
            "{failed:?}"
        );
        assert!(seam_is_spent());
        assert!(matches!(
            scene.store.attention_ledger_head(),
            Err(AttentionLedgerError::NoLedger)
        ));
        let closed = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(
                closed,
                Err(AttentionLedgerNotEnrolled::CreatedClosedOverEarlierRows)
            ),
            "{closed:?}"
        );
    }

    /// A RESOLUTION THAT WAS NOT WRITTEN CLOSES THE LEDGER. A completion's
    /// commit call fails. The witness was told to expect one more
    /// resolution and is told nothing after the failed call. When the
    /// completion was committed, the next act's reading finds the ledger at
    /// the announced count and counts it: nothing is closed. When it was
    /// not, the ledger holds fewer resolutions than were announced, which
    /// the witness cannot tell from a state put back to before the
    /// resolution: a read answers that an announcement is outstanding, the
    /// next act's reading unseats the witness, the ledger carries nothing
    /// and starts nothing, and a declared restore is the way back; the
    /// record, of the earlier epoch after it, is then the operator's to
    /// reconcile. This is the cost of a commit call that failed without
    /// committing, for a completion, a withdrawal, an end and a
    /// reconciliation alike; a start in the same place is rolled back by
    /// the witness's settling instead.
    #[tokio::test]
    async fn attention_resolution_not_written_after_a_failed_commit_call_unseats_the_witness() {
        use super::{
            ForcedCommitFailure, fail_the_next_ledger_commit_call as fail_the_next_commit_call,
            forced_ledger_commit_failure_is_spent as seam_is_spent,
        };
        use attention_dsl::AttentionWeighingRecord as Record;

        let awaiting = |scene: &Durable, item: &WorkItem| {
            scene.store.attention_records_awaiting_reconciliation_at(
                &item.realm_id,
                &item.namespace,
                attention_dsl::AttentionReconciliationScope::NamedRecord,
                Utc::now(),
            )
        };

        // Committed, and the call still fails: the next reading counts it.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a completion that was written").await;
        let item = scene.start_a_turn(&binding, &item).await;
        fail_the_next_commit_call(ForcedCommitFailure::AfterItCommitted);
        let failed = scene.complete(&binding, item.revision, 0);
        assert!(
            matches!(failed, Err(AttentionLedgerError::CommitNotKnown { .. })),
            "{failed:?}"
        );
        assert!(seam_is_spent());
        assert_eq!(
            scene.row(&binding).expect("row").weighing.record,
            Record::Weighed,
            "read again: the completion was written"
        );
        let read = awaiting(&scene, &item);
        assert!(
            matches!(read, Err(AttentionLedgerError::AnnouncementOutstanding)),
            "a read before any act settles nothing, got {read:?}"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate,
            "the next act's reading counts the resolution"
        );
        assert!(!scene.witness.unseated());
        assert!(awaiting(&scene, &item).is_ok());
        assert_eq!(head_counts(&scene), (1, 1));

        // Not committed: the next act's reading unseats the witness.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a completion that was not written").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        fail_the_next_commit_call(ForcedCommitFailure::BeforeItCommits);
        let failed = scene.complete(&binding, item.revision, 0);
        assert!(
            matches!(failed, Err(AttentionLedgerError::CommitNotKnown { .. })),
            "{failed:?}"
        );
        assert!(seam_is_spent());
        assert_eq!(
            scene.row(&binding),
            Some(started.clone()),
            "read again: nothing was written"
        );
        assert!(
            !scene.witness.unseated(),
            "nothing is settled by the failed call"
        );
        let read = awaiting(&scene, &item);
        assert!(
            matches!(read, Err(AttentionLedgerError::AnnouncementOutstanding)),
            "{read:?}"
        );
        let again = scene.complete(&binding, item.revision, 0);
        assert!(
            again.as_ref().is_err_and(machine_refused_through_the_store),
            "the same completion again is refused on a ledger that is not carried, got {again:?}"
        );
        assert!(
            scene.witness.unseated(),
            "the ledger holds fewer resolutions than were announced"
        );
        assert_eq!(
            scene.row(&binding),
            Some(started),
            "and nothing was written"
        );
        let read = awaiting(&scene, &item);
        assert!(
            matches!(read, Err(AttentionLedgerError::ContinuityNotCarried)),
            "{read:?}"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );

        // The way back: a declared restore, then the operator's
        // reconciliation of the record of the earlier epoch.
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        let reconciled = reconcile(&scene, &binding, &reconciliation(&binding, &item, 1))
            .expect("the reconciliation after the restore");
        assert_eq!(reconciled.record, Record::Baselined);
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate
        );
    }

    /// A NAMED WRITE MARKED DURING THE LATER START IS OWED AFTER ITS
    /// COMPLETION. While the one later start is outstanding, a write nobody
    /// is named for is refused and a named one is marked. The turn
    /// completes having weighed only its own start: the record is weighed
    /// there, the mark and its name stay, and one more turn is owed under
    /// the next count. A completion whose caller says the turn weighed
    /// through the marked revision clears no mark either: the write is
    /// owed the same. A later start during which nobody else wrote clears
    /// the mark it was made for, and a write nobody is named for after it
    /// finds the record closed.
    #[tokio::test]
    async fn attention_named_write_during_the_later_start_is_owed_after_its_completion() {
        use attention_dsl::AttentionWeighingRecord as Record;

        let operator = AttentionWriter::HostOperator {
            principal: "operator".to_string(),
        };
        let by_the_operator = || AttentionWriteAttribution::AnotherThanAPursuer {
            writer: operator.clone(),
        };

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("another's write during the later turn").await;
        let (item, _) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let later_start = item.revision;

        let item = scene.move_item(&item).await;
        let unattributed = scene.mark_unattributed(&binding);
        assert!(
            unattributed
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a write nobody is named for is not marked, got {unattributed:?}"
        );
        let item = scene.move_item(&item).await;
        let marked = scene
            .mark_written_by(&binding, by_the_operator())
            .expect("the operator's mark");
        assert_eq!(marked.marked_item_revision, item.revision);
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(operator.clone()),
            "the newer mark names its own writer"
        );

        let weighed = scene
            .complete(&binding, later_start, 1)
            .expect("the later turn's completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: Record::Weighed,
                started_over_record: Record::NoRecord,
                started_over_item_revision: 0,
                ..marked
            },
            "weighed at its start; the mark and the marker stay"
        );
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(operator.clone())
        );
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::Started { starts: 3 }
        );
        assert_eq!(head_counts(&scene), (3, 2));

        // The turn's caller says the turn weighed through the marked
        // revision itself: no caller clears a mark, and the write is owed
        // as before.
        let (item, binding) = scene
            .goal("the later turn's caller names the marked write")
            .await;
        let (item, _) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let later_start = item.revision;
        let item = scene.move_item(&item).await;
        let marked = scene
            .mark_written_by(&binding, by_the_operator())
            .expect("the operator's mark");
        let weighed = scene
            .complete_through(&binding, later_start, 1, item.revision)
            .expect("the later turn's completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: Record::Weighed,
                started_over_record: Record::NoRecord,
                started_over_item_revision: 0,
                ..marked
            },
            "the caller's value clears no mark"
        );
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(operator.clone())
        );
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::Started { starts: 3 }
        );

        // A later start during which nobody else wrote clears the mark it
        // was made for; a write nobody is named for after it finds the
        // record closed.
        let (item, binding) = scene.goal("the later turn nobody wrote during").await;
        let (item, _) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let weighed = scene
            .complete(&binding, item.revision, 1)
            .expect("the later turn's completion");
        assert_eq!(weighed.record, Record::Weighed);
        assert_eq!(weighed.weighed_item_revision, item.revision);
        assert_eq!(weighed.marked_item_revision, 0);
        assert_eq!(weighed.incomplete_end_starts, 1);
        assert_eq!(scene.row(&binding).expect("row").marked_by, None);
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::UpToDate
        );
        let item = scene.move_item(&item).await;
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::EndedIncomplete,
            "a later write nobody is named for finds the record closed"
        );
    }

    /// A START UNDER THE MARKER THAT STARTED NOTHING PUTS THE RECORD BACK,
    /// AND THE NAMED WRITE OWES ITS ONE TURN AGAIN. The one later start
    /// after an incomplete end is withdrawn (its hand-over was refused),
    /// or its run ended with the receipt's proof that no request was ever
    /// staged. In the same step the record is where it stood before that
    /// start: ended incomplete at the first start's revision, with the
    /// same marked revision and the same writer's name, the marker kept,
    /// the withdrawn count spent and no start outstanding. The count the
    /// withdrawn start was offered under starts nothing; the next count
    /// starts exactly one turn; a second offer starts nothing. The same
    /// over a record that was reconciled with the marker standing.
    #[tokio::test]
    async fn attention_start_under_the_marker_that_started_nothing_puts_the_mark_back() {
        use attention_dsl::AttentionWeighingRecord as Record;

        // Withdrawn.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("the later start is withdrawn").await;
        let (item, marked) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let started = scene.row(&binding).expect("row").weighing;
        assert_eq!(started.started_over_record, Record::EndedIncomplete);
        assert_eq!(
            started.started_over_item_revision,
            marked.weighed_item_revision
        );
        assert_eq!(started.marked_item_revision, marked.marked_item_revision);

        let withdrawn = withdraw(&scene, &binding, item.revision, 1).expect("the withdrawal");
        assert_eq!(
            withdrawn,
            AttentionWeighing {
                starts: 2,
                ..marked
            },
            "the record stands where it stood, the withdrawn count spent"
        );
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(another_member()),
            "the same writer's name"
        );
        assert!(
            matches!(
                scene.decide(&binding, &item, 1),
                AttentionTurnStartDecision::Refused { .. }
            ),
            "the withdrawn start's count starts nothing"
        );
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::Started { starts: 3 }
        );
        for offered in 2..=3 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::AlreadyStarted,
                "a second offer under {offered} starts nothing"
            );
        }
        assert!(
            scene
                .complete(&binding, item.revision, 1)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a completion of the withdrawn start settles nothing"
        );
        assert_eq!(head_counts(&scene), (3, 2));

        // Proven never staged.
        let (item, binding) = scene.goal("the later start staged nothing").await;
        let (item, marked) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let unnamed = AttentionTurnEnd {
            receipt_names_the_start: false,
            ..never_staged_end(item.revision, 1)
        };
        assert!(
            end_refused(&scene, &binding, &unnamed),
            "a receipt that does not name the start proves nothing"
        );
        let ended = end_turn(&scene, &binding, &never_staged_end(item.revision, 1))
            .expect("the end with no stage attempt");
        assert_eq!(
            ended,
            AttentionWeighing {
                starts: 2,
                ..marked
            }
        );
        assert_eq!(
            scene.row(&binding).expect("row").marked_by,
            Some(another_member())
        );
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::Started { starts: 3 }
        );
        assert_eq!(
            scene.decide(&binding, &item, 3),
            AttentionTurnStartDecision::AlreadyStarted
        );

        // Over a record that was reconciled with the marker standing.
        let (item, binding) = scene.goal("withdrawn over a baseline").await;
        let (item, _) = reconciled_with_the_marker(&scene, &binding, &item).await;
        let item = scene.move_item(&item).await;
        let marked = scene.mark(&binding).expect("the named mark");
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        let withdrawn = withdraw(&scene, &binding, item.revision, 1).expect("the withdrawal");
        assert_eq!(
            withdrawn,
            AttentionWeighing {
                starts: 2,
                ..marked
            }
        );
        assert_eq!(withdrawn.record, Record::Baselined);
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::Started { starts: 3 }
        );
    }

    /// WHERE THE PROOF CANNOT BE SHOWN THE MARK IS NOT PUT BACK. The start
    /// made under the marker is withdrawn after the claim it was made
    /// under stopped standing (another owner holds the item now), or after
    /// its binding was paused: the record is put back where it stood
    /// without the mark and without the writer's name, and nothing starts
    /// under any count. A new named write opens it again, for one turn.
    #[tokio::test]
    async fn attention_start_under_the_marker_withdrawn_without_its_claim_or_binding_stays_closed()
    {
        use attention_dsl::AttentionWeighingRecord as Record;

        // The claim the start was made under no longer stands.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("withdrawn under another's claim").await;
        let (item, marked) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let started_at = item.revision;
        let another = WorkOwner::new(WorkOwnerKey::agent("another-owner").expect("owner key"));
        let item = scene.claim(&item, another).await;
        let withdrawn = withdraw(&scene, &binding, started_at, 1).expect("the withdrawal");
        assert_eq!(
            withdrawn,
            AttentionWeighing {
                starts: 2,
                marked_item_revision: 0,
                ..marked
            },
            "put back where it stood, without the mark"
        );
        assert_eq!(withdrawn.record, Record::EndedIncomplete);
        assert_eq!(scene.row(&binding).expect("row").marked_by, None);
        let item = scene.release(&item).await;
        for offered in 0..=3 {
            let decision = scene.decide(&binding, &item, offered);
            assert_eq!(
                decision,
                AttentionTurnStartDecision::EndedIncomplete,
                "offered under {offered}"
            );
        }

        // A write nobody is named for, and the target's own claim (which
        // binds the record again): still closed.
        let item = scene.move_item(&item).await;
        let unattributed = scene.mark_unattributed(&binding);
        assert!(
            unattributed
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a write nobody is named for is not marked, got {unattributed:?}"
        );
        let owner = WorkOwner::new(binding.target.owner_key().expect("target key"));
        let item = scene.claim(&item, owner).await;
        for offered in 0..=3 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::EndedIncomplete,
                "under the target's claim, offered under {offered}"
            );
        }
        let closed = scene.row(&binding).expect("row");
        assert_eq!(closed.weighing.marked_item_revision, 0);
        assert_eq!(closed.marked_by, None);

        // A new named write opens it, for one turn.
        let item = scene.move_item(&item).await;
        scene.mark(&binding).expect("a new named mark");
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::Started { starts: 3 }
        );

        // The binding was paused while the start was outstanding.
        let (item, binding) = scene.goal("withdrawn while paused").await;
        let (item, marked) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let paused = pause(&scene, &binding).await;
        let withdrawn = withdraw(&scene, &paused, item.revision, 1).expect("the withdrawal");
        assert_eq!(
            withdrawn,
            AttentionWeighing {
                starts: 2,
                marked_item_revision: 0,
                ..marked
            }
        );
        assert_eq!(scene.row(&paused).expect("row").marked_by, None);

        // The same for the end that staged nothing.
        let (item, binding) = scene.goal("never staged under another's claim").await;
        let (item, marked) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let started_at = item.revision;
        let another = WorkOwner::new(WorkOwnerKey::agent("another-owner").expect("owner key"));
        scene.claim(&item, another).await;
        let ended = end_turn(&scene, &binding, &never_staged_end(started_at, 1))
            .expect("the end with no stage attempt");
        assert_eq!(
            ended,
            AttentionWeighing {
                starts: 2,
                marked_item_revision: 0,
                ..marked
            }
        );
        assert_eq!(scene.row(&binding).expect("row").marked_by, None);

        // Continuity is not carried: nothing is withdrawn at all, and the
        // start stays outstanding.
        let (item, binding) = scene
            .goal("withdrawn on a ledger that is not carried")
            .await;
        let (item, _) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let started = scene.row(&binding).expect("row");
        let head = scene.store.attention_ledger_head().expect("the head");
        scene.witness.seat_on(&AttentionLedgerHeadFacts {
            committed_starts: head.committed_starts + 1,
            ..head.clone()
        });
        let uncarried = withdraw(&scene, &binding, item.revision, 1);
        assert!(
            uncarried.is_err(),
            "a withdrawal on a ledger that is not carried is refused, got {uncarried:?}"
        );
        assert_eq!(scene.row(&binding), Some(started));
        scene.witness.seat_on(&head);
    }

    /// A SECOND INCOMPLETE END NAMES THE LATER START. An end with several
    /// stage attempts is recorded as an end with one. The one later start
    /// ends incomplete as well: the marker then names the later count, the
    /// mark that start was made for is cleared with its name (that write
    /// was attempted and is never owed again), the first end is named
    /// nowhere any more, and one acknowledgment, naming the later count,
    /// clears the marker. An acknowledgment naming the first count is
    /// refused.
    #[tokio::test]
    async fn attention_second_incomplete_end_names_the_later_start() {
        use attention_dsl::AttentionWeighingRecord as Record;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("two incomplete ends").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row").weighing;
        let first = end_turn(
            &scene,
            &binding,
            &AttentionTurnEnd {
                stage_attempts: 3,
                ..incomplete_end(item.revision, 0)
            },
        )
        .expect("the end after several stage attempts");
        assert_eq!(
            first,
            AttentionWeighing {
                record: Record::EndedIncomplete,
                incomplete_end_starts: 1,
                ..started
            }
        );

        let item = scene.move_item(&item).await;
        scene.mark(&binding).expect("the named mark");
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        let second =
            end_turn(&scene, &binding, &incomplete_end(item.revision, 1)).expect("the second end");
        assert_eq!(
            second,
            AttentionWeighing {
                record: Record::EndedIncomplete,
                weighed_item_revision: item.revision,
                starts: 2,
                incomplete_end_starts: 2,
                ..started
            },
            "the marker names the later start; the mark it was made for is cleared"
        );
        assert_eq!(scene.row(&binding).expect("row").marked_by, None);
        for offered in 0..=2 {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::EndedIncomplete,
                "offered under {offered}"
            );
        }

        let naming_the_first = reconcile(&scene, &binding, &acknowledgment(&binding, &item, 1));
        assert!(
            naming_the_first
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "the first end is named nowhere any more, got {naming_the_first:?}"
        );
        let acknowledged = reconcile(&scene, &binding, &acknowledgment(&binding, &item, 2))
            .expect("the acknowledgment of the later end");
        assert_eq!(acknowledged.record, Record::Baselined);
        assert_eq!(acknowledged.incomplete_end_starts, 0);
        assert_eq!(
            acknowledged.marked_item_revision, 0,
            "the acknowledgment does not bring the cleared mark back"
        );
        assert_eq!(scene.row(&binding).expect("row").marked_by, None);
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::UpToDate
        );
        assert_eq!(
            receipts(&scene),
            vec![AttentionReconciliationReceipt {
                acknowledged_incomplete_end_starts: 2,
                ..receipt(&binding, item.revision, 2, Record::EndedIncomplete)
            }]
        );
    }

    /// THE PRUNE LEAVES A BINDING WHOSE ROW CARRIES AN UNACKNOWLEDGED END.
    /// The acknowledgment reads the binding, so a marker whose binding is
    /// gone could be cleared by no act. A replaced binding whose record
    /// was reconciled with the marker standing is left by the store's
    /// prune; the acknowledgment reaches it; then the prune removes it.
    /// Both stores ask the one rule.
    ///
    /// THE BINDING MADE IN ITS PLACE BEGINS UNRESOLVED. The unacknowledged
    /// end is the same fact beside a reconciled record as beside an ended
    /// one: a replacement is no new instruction that lifts the caution. Its
    /// first record is unresolved, a later write nobody is named for starts
    /// nothing on it under any count, and the acknowledgment of the replaced
    /// binding's end does not open it: only its own reconciliation does.
    #[tokio::test]
    async fn attention_prune_leaves_a_binding_whose_row_carries_an_unacknowledged_end() {
        use attention_dsl::AttentionWeighingRecord as Record;

        async fn prune_all(service: &WorkGraphService) -> u64 {
            service
                .prune_terminal_attention(AttentionPruneRequest::default())
                .await
                .expect("prune")
                .pruned
        }
        async fn stored(service: &WorkGraphService, binding: &WorkAttentionBinding) -> bool {
            service
                .attention_binding(AttentionBindingRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .is_ok()
        }

        let scene = Durable::new(true);
        let (item, first) = scene.goal("pruned with its end unacknowledged").await;
        let (item, _) = reconciled_with_the_marker(&scene, &first, &item).await;
        let (replaced, successor) = scene.reassign(&first, session_target()).await;
        assert_eq!(
            scene.row(&successor).map(|row| row.weighing),
            Some(unresolved()),
            "a binding made in place of one whose end nobody acknowledged begins unresolved"
        );
        let item = scene.move_item(&item).await;
        for offered in 0..=2 {
            assert_eq!(
                scene.decide(&successor, &item, offered),
                AttentionTurnStartDecision::Unresolved,
                "offered under {offered}"
            );
        }
        assert_eq!(
            scene.row(&successor).map(|row| row.weighing),
            Some(unresolved()),
            "nothing was written"
        );
        let rows_before = scene.ledger_rows();

        assert_eq!(
            prune_all(&scene.service).await,
            0,
            "a binding whose settled row carries the marker is left"
        );
        assert!(stored(&scene.service, &replaced).await);
        assert_eq!(scene.ledger_rows(), rows_before);

        let item = scene.item(&item).await;
        let acknowledged = reconcile(&scene, &replaced, &acknowledgment(&replaced, &item, 1))
            .expect("the acknowledgment reaches the replaced binding");
        assert_eq!(acknowledged.record, Record::Baselined);
        assert_eq!(acknowledged.weighed_item_revision, item.revision);
        assert_eq!(acknowledged.incomplete_end_starts, 0);
        assert_eq!(
            prune_all(&scene.service).await,
            1,
            "its end acknowledged, the replaced binding is pruned"
        );
        assert!(!stored(&scene.service, &replaced).await);

        // The acknowledgment of the replaced binding's end does not open
        // the binding made in its place; its own reconciliation does.
        assert_eq!(
            scene.decide(&successor, &item, 0),
            AttentionTurnStartDecision::Unresolved
        );
        let opened = reconcile(&scene, &successor, &reconciliation(&successor, &item, 0))
            .expect("the successor's own reconciliation");
        assert_eq!(opened.record, Record::Baselined);
        assert_eq!(opened.weighed_item_revision, item.revision);
        assert_eq!(opened.incomplete_end_starts, 0);

        // The one rule, as both stores ask it.
        let row = scene.row(&replaced).expect("the row stays");
        let epoch = row.epoch;
        assert!(!super::row_keeps_its_binding(&row, epoch));
        let carrying = AttentionLedgerRow {
            weighing: AttentionWeighing {
                incomplete_end_starts: 1,
                ..row.weighing
            },
            ..row
        };
        assert!(super::row_keeps_its_binding(&carrying, epoch));
    }

    /// THE ACKNOWLEDGMENT IS TAKEN ON A PAUSED BINDING, AND NOT BESIDE A
    /// LATER START. A pause governs starts, not the operator's word: a
    /// paused binding's standing end is acknowledged at once, and so is
    /// the end of a paused binding whose record moved on. While a later
    /// start is outstanding the acknowledgment is refused and nothing is
    /// written: that start's own end comes first. After its completion the
    /// acknowledgment is taken and settles the record at the item's
    /// revision, so a write made during that start and nobody is named
    /// for owes nothing.
    #[tokio::test]
    async fn attention_incomplete_end_is_acknowledged_on_a_paused_binding_not_beside_a_later_start()
    {
        use attention_dsl::AttentionWeighingRecord as Record;

        // Paused, the record still at the end.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("acknowledged while paused").await;
        let item = scene.start_a_turn(&binding, &item).await;
        end_turn(&scene, &binding, &incomplete_end(item.revision, 0)).expect("the incomplete end");
        let paused = pause(&scene, &binding).await;
        let item = scene.item(&item).await;
        let at_once = reconcile(&scene, &paused, &acknowledgment(&paused, &item, 1))
            .expect("the acknowledging reconciliation of a paused binding");
        assert_eq!(at_once.record, Record::Baselined);
        assert_eq!(at_once.incomplete_end_starts, 0);

        // Paused, the record moved on.
        let (item, binding) = scene.goal("reconciled, paused, acknowledged").await;
        let (item, reconciled) = reconciled_with_the_marker(&scene, &binding, &item).await;
        let paused = pause(&scene, &binding).await;
        let item = scene.item(&item).await;
        let acknowledged = reconcile(&scene, &paused, &acknowledgment(&paused, &item, 1))
            .expect("the acknowledgment on a paused binding");
        assert_eq!(
            acknowledged,
            AttentionWeighing {
                weighed_item_revision: item.revision,
                incomplete_end_starts: 0,
                ..reconciled
            }
        );

        // Beside a later start that is still outstanding: refused.
        let (item, binding) = scene.goal("not acknowledged beside a later start").await;
        let (item, _) = later_start_after_an_incomplete_end(&scene, &binding, &item).await;
        let later_start = item.revision;
        let started = scene.row(&binding).expect("row");
        let receipts_before = receipts(&scene).len();
        let beside = reconcile(&scene, &binding, &acknowledgment(&binding, &item, 1));
        assert!(
            matches!(
                beside,
                Err(AttentionLedgerError::AcknowledgmentAwaitsALaterStart {
                    outstanding_starts: 2
                })
            ),
            "the refusal names the outstanding start, got {beside:?}"
        );
        assert_eq!(scene.row(&binding), Some(started));
        assert_eq!(
            receipts(&scene).len(),
            receipts_before,
            "a refusal leaves no receipt"
        );

        let item = scene.move_item(&item).await;
        let weighed = scene
            .complete(&binding, later_start, 1)
            .expect("the later turn's completion");
        assert_eq!(weighed.record, Record::Weighed);
        assert_eq!(weighed.incomplete_end_starts, 1);
        let acknowledged = reconcile(&scene, &binding, &acknowledgment(&binding, &item, 1))
            .expect("the acknowledgment after the later start ended");
        assert_eq!(acknowledged.record, Record::Baselined);
        assert_eq!(acknowledged.weighed_item_revision, item.revision);
        assert_eq!(acknowledged.incomplete_end_starts, 0);
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::UpToDate,
            "the write made during the later start owes nothing"
        );
    }

    /// THE END IS THE ACTIVE BINDING'S, ON A RECORD ITS ITEM CARRIES. A
    /// binding that was replaced while its turn ran takes no end: its
    /// record stays started and is the operator's. A record ahead of its
    /// item takes none either, whichever revision the end names.
    #[tokio::test]
    async fn attention_incomplete_end_is_refused_for_a_replaced_binding_and_a_record_ahead() {
        let scene = Durable::new(true);
        let (item, first) = scene.goal("ended after it was replaced").await;
        let item = scene.start_a_turn(&first, &item).await;
        let (replaced, _) = scene.reassign(&first, session_target()).await;
        let started = scene.row(&replaced).expect("row");
        assert!(
            end_refused(&scene, &replaced, &incomplete_end(item.revision, 0)),
            "a replaced binding: the end is refused"
        );
        assert_eq!(scene.row(&replaced), Some(started));

        let (item, binding) = scene.goal("ended ahead of its item").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let row = scene.row(&binding).expect("row");
        let ahead = AttentionWeighing {
            weighed_item_revision: item.revision + 5,
            ..row.weighing
        };
        scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = ?1 WHERE binding_id = ?2",
                rusqlite::params![
                    serde_json::to_string(&ahead).expect("json"),
                    binding.binding_id.as_str()
                ],
            )
            .expect("write the row");
        for named in [item.revision, item.revision + 5] {
            assert!(
                end_refused(&scene, &binding, &incomplete_end(named, 0)),
                "a record ahead of its item: the end naming {named} is refused"
            );
        }
        assert_eq!(scene.row(&binding).map(|row| row.weighing), Some(ahead));
    }

    /// The granted, attributed reconciliation of `binding`'s attempt
    /// `offered_starts`, fenced by `item`'s revision.
    fn reconciliation(
        binding: &WorkAttentionBinding,
        item: &WorkItem,
        offered_starts: u64,
    ) -> AttentionReconciliation {
        AttentionReconciliation {
            expected_binding_revision: binding.machine_state.revision,
            fenced_item_revision: item.revision,
            offered_starts,
            grant: attention_dsl::AttentionReconciliationGrant::HostOperator,
            scope: attention_dsl::AttentionReconciliationScope::NamedRecord,
            acknowledges_incomplete_end: false,
            principal: "operator".to_string(),
            reason: "the row reconciles the attempt".to_string(),
        }
    }

    fn reconcile(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        reconciliation: &AttentionReconciliation,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        scene.store.reconcile_attention_weighing_at(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
            reconciliation,
            Utc::now(),
        )
    }

    /// The durable store's receipts with their times set to one fixed
    /// instant, so a row compares what an act left without its clock.
    fn receipts(scene: &Durable) -> Vec<AttentionReconciliationReceipt> {
        timeless(
            scene
                .store
                .attention_reconciliations()
                .expect("the receipts' read"),
        )
    }

    fn timeless(
        receipts: Vec<AttentionReconciliationReceipt>,
    ) -> Vec<AttentionReconciliationReceipt> {
        receipts
            .into_iter()
            .map(|receipt| AttentionReconciliationReceipt {
                at: DateTime::<Utc>::UNIX_EPOCH,
                ..receipt
            })
            .collect()
    }

    /// The receipt the helper `reconciliation` leaves for `binding`.
    fn receipt(
        binding: &WorkAttentionBinding,
        item_revision: u64,
        starts: u64,
        reconciled_from: attention_dsl::AttentionWeighingRecord,
    ) -> AttentionReconciliationReceipt {
        AttentionReconciliationReceipt {
            binding_id: binding.binding_id.as_str().to_string(),
            item_id: binding.work_ref.item_id.as_str().to_string(),
            item_revision,
            starts,
            reconciled_from,
            acknowledged_incomplete_end_starts: 0,
            kept_marked_item_revision: 0,
            principal: "operator".to_string(),
            reason: "the row reconciles the attempt".to_string(),
            at: DateTime::<Utc>::UNIX_EPOCH,
        }
    }

    /// The store refused the act before the machine was asked.
    fn refused_as_invalid_input(answer: &Result<AttentionWeighing, AttentionLedgerError>) -> bool {
        matches!(
            answer,
            Err(AttentionLedgerError::Store(inner))
                if matches!(**inner, WorkGraphError::InvalidInput(_))
        )
    }

    /// RECONCILIATION IS GRANTED, FENCED AND ATTRIBUTED. The way out of
    /// "started" is one act: granted by the host, fenced by the item's
    /// revision, naming the attempt's count and the binding's revision, with
    /// a principal and a reason. An act that differs from the accepted one
    /// in one of those is refused and writes nothing, before and after the
    /// item moves; the accepted one leaves the record baselined at the
    /// item's revision with its count kept, and a receipt.
    #[tokio::test]
    async fn attention_reconciliation_needs_a_grant_the_item_revision_and_the_attempt() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("an attempt nobody accounts for").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        let good = reconciliation(&binding, &item, 1);

        let refused_by_the_machine = [
            (
                "no grant",
                AttentionReconciliation {
                    grant: attention_dsl::AttentionReconciliationGrant::NotGranted,
                    scope: attention_dsl::AttentionReconciliationScope::NamedRecord,
                    ..good.clone()
                },
            ),
            (
                "an older item revision",
                AttentionReconciliation {
                    fenced_item_revision: item.revision - 1,
                    ..good.clone()
                },
            ),
            (
                "a newer item revision",
                AttentionReconciliation {
                    fenced_item_revision: item.revision + 1,
                    ..good.clone()
                },
            ),
            (
                "an earlier attempt",
                AttentionReconciliation {
                    offered_starts: 0,
                    ..good.clone()
                },
            ),
            (
                "an attempt that was never made",
                AttentionReconciliation {
                    offered_starts: 2,
                    ..good.clone()
                },
            ),
            (
                "another binding revision",
                AttentionReconciliation {
                    expected_binding_revision: good.expected_binding_revision + 1,
                    ..good.clone()
                },
            ),
        ];
        for (what, act) in &refused_by_the_machine {
            assert!(
                reconcile(&scene, &binding, act)
                    .as_ref()
                    .is_err_and(machine_refused_through_the_store),
                "a reconciliation with {what} is refused by the machine"
            );
            assert_eq!(scene.row(&binding), Some(started.clone()), "{what}");
        }
        let unattributed = [
            (
                "no principal",
                AttentionReconciliation {
                    principal: "  ".to_string(),
                    ..good.clone()
                },
            ),
            (
                "no reason",
                AttentionReconciliation {
                    reason: String::new(),
                    ..good.clone()
                },
            ),
        ];
        for (what, act) in &unattributed {
            assert!(
                refused_as_invalid_input(&reconcile(&scene, &binding, act)),
                "a reconciliation with {what} is refused"
            );
            assert_eq!(scene.row(&binding), Some(started.clone()), "{what}");
        }
        assert!(
            receipts(&scene).is_empty(),
            "a refused act leaves no receipt"
        );

        // The fence follows the item: once the item has moved, the act that
        // named the revision before is refused and the one that names the
        // item's revision now is accepted, across a reopen.
        let moved = scene.move_item(&item).await;
        assert!(
            reconcile(&scene, &binding, &good)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "the item moved past the fence"
        );
        assert_eq!(scene.row(&binding), Some(started.clone()));
        let scene = scene.reopen();
        let reconciled = reconcile(&scene, &binding, &reconciliation(&binding, &moved, 1))
            .expect("the reconciliation");
        assert_eq!(
            reconciled,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Baselined,
                weighed_item_revision: moved.revision,
                ..started.weighing
            }
        );
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing, reconciled);
        assert_eq!(row.row_revision, started.row_revision + 1);
        assert_eq!(
            receipts(&scene),
            vec![receipt(
                &binding,
                moved.revision,
                1,
                attention_dsl::AttentionWeighingRecord::Started
            )]
        );
    }

    /// NO REPLAY AFTER A RECONCILIATION. The reconciled attempt is not
    /// started again: at the reconciled revision nothing is owed under any
    /// count, no mark reopens it, the reconciled start's own completion,
    /// arriving late, completes nothing, and the same act a second time is
    /// refused and leaves no second receipt, across a reopen. Only a later
    /// write owes a turn, and that turn is a new start under the next count.
    #[tokio::test]
    async fn attention_reconciliation_starts_nothing_and_is_not_repeated() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("reconciled, then left alone").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let act = reconciliation(&binding, &item, 1);
        reconcile(&scene, &binding, &act).expect("the reconciliation");
        let reconciled = scene.row(&binding).expect("row");
        assert_eq!(
            reconciled.weighing.record,
            attention_dsl::AttentionWeighingRecord::Baselined
        );
        assert_eq!(reconciled.weighing.starts, 1);

        let scene = scene.reopen();
        for offered in [0, 1, 2] {
            assert_eq!(
                scene.decide(&binding, &item, offered),
                AttentionTurnStartDecision::UpToDate
            );
        }
        assert!(
            scene
                .mark(&binding)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "no mark reopens the reconciled revision"
        );
        assert!(
            scene
                .complete(&binding, item.revision, 0)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "the reconciled start's completion, arriving late, completes nothing"
        );
        assert!(
            reconcile(&scene, &binding, &act)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "the same act a second time is refused"
        );
        assert_eq!(scene.row(&binding), Some(reconciled));
        assert_eq!(receipts(&scene).len(), 1);

        let moved = scene.move_item(&item).await;
        scene
            .mark(&binding)
            .expect("a mark once the item has moved");
        assert_eq!(
            scene.decide(&binding, &moved, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        assert!(
            scene
                .complete(&binding, item.revision, 0)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "the reconciled start's completion does not complete the new start"
        );
        scene
            .complete(&binding, moved.revision, 1)
            .expect("the new start's own completion");
    }

    /// ABANDONMENT ALONE RECONCILES NOTHING, AND EVERY RECORD OF THE ITEM
    /// COUNTS. A replacement leaves the replaced binding's row at "started"
    /// and begins unresolved. Reconciling the replacement's record closes
    /// that record only: while the replaced binding's row stands at
    /// "started", another binding of the item still begins unresolved. The
    /// record of the replaced binding, which is no longer Active, is
    /// reconciled by the same act. Once no record of the item leaves an
    /// attempt open, the next binding begins baselined and is weighed as
    /// ever.
    #[tokio::test]
    async fn attention_reconciliation_is_per_record_and_abandonment_reconciles_nothing() {
        let scene = Durable::new(true);
        let (item, first) = scene.goal("replaced while started").await;
        let item = scene.start_a_turn(&first, &item).await;
        let (replaced, second) = scene.reassign(&first, session_target()).await;
        let started = scene.row(&replaced).expect("row");
        assert_eq!(
            started.weighing.record,
            attention_dsl::AttentionWeighingRecord::Started
        );
        assert_closed_unresolved(&scene, &second, &item);
        assert!(
            receipts(&scene).is_empty(),
            "a replacement reconciles nothing"
        );

        // The replacement's record never started: its attempt count is 0.
        let item = scene.item(&item).await;
        let reconciled =
            reconcile(&scene, &second, &reconciliation(&second, &item, 0)).expect("second");
        assert_eq!(
            reconciled,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Baselined,
                weighed_item_revision: item.revision,
                bound_claimed_at_utc_ms: 0,
                starts: 0,
                started_claimed_at_utc_ms: 0,
                incomplete_end_starts: 0,
                marked_item_revision: 0,
                ..Default::default()
            }
        );
        assert_eq!(
            scene.decide(&second, &item, 0),
            AttentionTurnStartDecision::UpToDate
        );
        assert_eq!(
            scene.row(&replaced),
            Some(started),
            "the replaced row stands"
        );

        let beside = scene.bind(&item, session_target()).await;
        let item = scene.item(&item).await;
        assert_closed_unresolved(&scene, &beside, &item);

        reconcile(&scene, &replaced, &reconciliation(&replaced, &item, 1))
            .expect("the replaced binding's record");
        reconcile(&scene, &beside, &reconciliation(&beside, &item, 0)).expect("beside");
        assert_eq!(
            receipts(&scene)
                .iter()
                .map(|receipt| (receipt.binding_id.clone(), receipt.reconciled_from))
                .collect::<Vec<_>>(),
            vec![
                (
                    second.binding_id.as_str().to_string(),
                    attention_dsl::AttentionWeighingRecord::Unresolved
                ),
                (
                    replaced.binding_id.as_str().to_string(),
                    attention_dsl::AttentionWeighingRecord::Started
                ),
                (
                    beside.binding_id.as_str().to_string(),
                    attention_dsl::AttentionWeighingRecord::Unresolved
                ),
            ]
        );

        let next = scene.bind(&item, session_target()).await;
        assert_eq!(
            scene.row(&next).map(|row| row.weighing.record),
            Some(attention_dsl::AttentionWeighingRecord::Baselined),
            "with every record of the item reconciled, the next binding begins baselined"
        );
        let item = scene.item(&item).await;
        scene.start_a_turn(&next, &item).await;
    }

    /// The memory store reconciles through the same machine: no grant is
    /// refused and leaves no receipt; the granted act leaves the record
    /// baselined with its count kept, one receipt, and nothing owed.
    #[tokio::test]
    async fn attention_reconciliation_in_the_memory_store_follows_the_same_machine() {
        let scene = Scene::new("reconciled in memory").await;
        let now = Utc::now();
        scene.mark_at(now).await;
        assert_eq!(
            scene.decide_at(scene.item.revision, 0, now).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let good = AttentionReconciliation {
            expected_binding_revision: scene.binding_revision(),
            fenced_item_revision: scene.item.revision,
            offered_starts: 1,
            grant: attention_dsl::AttentionReconciliationGrant::HostOperator,
            scope: attention_dsl::AttentionReconciliationScope::NamedRecord,
            principal: "operator".to_string(),
            reason: "the row reconciles the attempt".to_string(),
            acknowledges_incomplete_end: false,
        };
        let not_granted = AttentionReconciliation {
            grant: attention_dsl::AttentionReconciliationGrant::NotGranted,
            scope: attention_dsl::AttentionReconciliationScope::NamedRecord,
            ..good.clone()
        };
        let refused = scene
            .store
            .reconcile_attention_weighing(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                &not_granted,
            )
            .await;
        assert!(
            refused
                .as_ref()
                .is_err_and(machine_refused_through_the_store)
        );
        assert!(scene.store.attention_reconciliations().await.is_empty());

        let reconciled = scene
            .store
            .reconcile_attention_weighing(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                &good,
            )
            .await
            .expect("the reconciliation");
        assert_eq!(
            reconciled.record,
            attention_dsl::AttentionWeighingRecord::Baselined
        );
        assert_eq!(reconciled.weighed_item_revision, scene.item.revision);
        assert_eq!(reconciled.starts, 1);
        assert_eq!(
            timeless(scene.store.attention_reconciliations().await),
            vec![receipt(
                &scene.binding,
                scene.item.revision,
                1,
                attention_dsl::AttentionWeighingRecord::Started
            )]
        );
        assert_eq!(
            scene.decide_at(scene.item.revision, 1, now).await,
            AttentionTurnStartDecision::UpToDate
        );
    }

    /// AFTER A DECLARED RESTORE THE RECONCILIATION IS THE WAY BACK. The
    /// host's restore procedure declares the restore before anything is
    /// started: every earlier row then reads untrusted, across a reopen. The
    /// same granted, fenced, attributed act takes such a row whatever its
    /// record says and carries it into the ledger's epoch, baselined at the
    /// item's revision with its count kept; from there it is weighed as
    /// ever. A row that was not reconciled stays closed, and a row that
    /// names another target is never taken.
    #[tokio::test]
    async fn attention_reconciliation_carries_a_row_into_the_epoch_after_a_declared_restore() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("restored, then reconciled").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene
            .complete(&binding, item.revision, 0)
            .expect("the turn's completion");
        let weighed = scene.row(&binding).expect("row");
        assert_eq!(
            weighed.weighing.record,
            attention_dsl::AttentionWeighingRecord::Weighed
        );
        let (other_item, other) = scene.goal("restored and left alone").await;

        let epoch = scene
            .store
            .declare_attention_ledger_restored()
            .expect("the declared restore")
            .expect("a ledger");
        assert_eq!(epoch, weighed.epoch + 1);
        let scene = scene.reopen();
        let moved = scene.move_item(&item).await;
        assert_untrusted(&scene, &binding, &moved);
        assert_untrusted(&scene, &other, &other_item);

        let act = reconciliation(&binding, &moved, 1);
        let not_granted = AttentionReconciliation {
            grant: attention_dsl::AttentionReconciliationGrant::NotGranted,
            scope: attention_dsl::AttentionReconciliationScope::NamedRecord,
            ..act.clone()
        };
        assert!(
            reconcile(&scene, &binding, &not_granted)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a restored row is not reconciled without the grant"
        );
        let reconciled = reconcile(&scene, &binding, &act).expect("the reconciliation");
        assert_eq!(
            reconciled,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::Baselined,
                weighed_item_revision: moved.revision,
                ..weighed.weighing
            }
        );
        assert_eq!(scene.row(&binding).expect("row").epoch, epoch);
        assert_eq!(
            receipts(&scene),
            vec![receipt(
                &binding,
                moved.revision,
                1,
                attention_dsl::AttentionWeighingRecord::Weighed
            )]
        );
        assert_eq!(
            scene.decide(&binding, &moved, 1),
            AttentionTurnStartDecision::UpToDate
        );
        // Weighed as ever from here: the next write owes one start, under
        // the next count.
        let next = scene.move_item(&moved).await;
        scene
            .mark(&binding)
            .expect("a mark once the item has moved");
        assert_eq!(
            scene.decide(&binding, &next, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );

        // The row that was not reconciled is still closed, and once it names
        // another target the act does not take it.
        assert_untrusted(&scene, &other, &other_item);
        let renamed = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET target_key = 'another target'
                  WHERE binding_id = ?1",
                rusqlite::params![other.binding_id.as_str()],
            )
            .expect("rename the row's target");
        assert_eq!(renamed, 1);
        assert!(
            reconcile(&scene, &other, &reconciliation(&other, &other_item, 0))
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a row that names another target is never reconciled"
        );
    }

    /// The machine refused the named act, typed.
    fn refused_act(
        answer: &Result<AttentionWeighing, AttentionLedgerError>,
        act: &'static str,
    ) -> bool {
        matches!(answer, Err(AttentionLedgerError::Refused { act: refused, .. }) if *refused == act)
    }

    /// A TURN THAT RAN DID END. The completion asks no binding revision and
    /// is accepted in every phase: a turn whose binding was paused while it
    /// ran, and one whose binding was replaced, complete all the same, each
    /// only for its own start. A refused completion is the machine's typed
    /// refusal, not a string.
    #[tokio::test]
    async fn attention_completion_is_accepted_whatever_was_done_to_the_binding() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("paused while its turn ran").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let paused = scene
            .service
            .pause_attention(AttentionPauseRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: binding.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause")
            .attention;
        assert!(
            refused_act(
                &scene.complete(&paused, item.revision, 1),
                "the turn completion"
            ),
            "a completion of a start that was never made is refused, typed"
        );
        let weighed = scene
            .complete(&paused, item.revision, 0)
            .expect("the completion of a turn whose binding was paused");
        assert_eq!(
            weighed.record,
            attention_dsl::AttentionWeighingRecord::Weighed
        );

        let (item, binding) = scene.goal("replaced while its turn ran").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let (replaced, replacement) = scene.reassign(&binding, session_target()).await;
        assert_closed_unresolved(&scene, &replacement, &item);
        let weighed = scene
            .complete(&replaced, item.revision, 0)
            .expect("the completion of a turn whose binding was replaced");
        assert_eq!(
            weighed.record,
            attention_dsl::AttentionWeighingRecord::Weighed
        );
        // The replacement was created beside an open start: it stays
        // unresolved until it is reconciled, whatever ended since.
        assert_closed_unresolved(&scene, &replacement, &item);
    }

    /// A REFUSED HAND-OVER IS WITHDRAWN, NOTHING ELSE IS. The withdrawal names
    /// the start exactly: the revision it was decided at and the count it was
    /// offered under. It leaves the turn owed and the count spent, so the
    /// next start is made under the next count; the ledger's own count of
    /// committed starts is never lowered. Another count, another revision, a
    /// record that is not started and a second withdrawal are refused.
    #[tokio::test]
    async fn attention_withdrawal_takes_back_exactly_the_start_whose_hand_over_was_refused() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("handed over to nobody").await;
        let withdraw = |item_revision: u64, offered_starts: u64| {
            scene.store.withdraw_attention_turn_start(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                item_revision,
                offered_starts,
            )
        };
        assert!(
            refused_act(&withdraw(item.revision, 0), "the withdrawal of a start"),
            "a record that is not started has no start to withdraw"
        );
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");
        for (what, item_revision, offered) in [
            ("another count", item.revision, 1),
            ("another revision", item.revision - 1, 0),
        ] {
            assert!(
                refused_act(
                    &withdraw(item_revision, offered),
                    "the withdrawal of a start"
                ),
                "a withdrawal with {what} is refused"
            );
            assert_eq!(scene.row(&binding), Some(started.clone()), "{what}");
        }

        let withdrawn = withdraw(item.revision, 0).expect("the withdrawal");
        assert_eq!(
            withdrawn,
            AttentionWeighing {
                record: attention_dsl::AttentionWeighingRecord::NeverWeighed,
                weighed_item_revision: 0,
                ..started.weighing
            }
        );
        assert!(
            refused_act(&withdraw(item.revision, 0), "the withdrawal of a start"),
            "a start is withdrawn once"
        );
        assert!(
            scene
                .complete(&binding, item.revision, 0)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "a withdrawn start takes no completion"
        );
        // Owed again: the next start is made under the next count.
        assert!(
            matches!(
                scene.decide(&binding, &item, 0),
                AttentionTurnStartDecision::Refused { .. }
            ),
            "the withdrawn start's count is spent"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        let head = scene.store.attention_ledger_head().expect("the head");
        assert_eq!(
            head.committed_starts, 2,
            "a withdrawal does not lower the ledger's count of committed starts"
        );
        assert_eq!(head.store_identity.len(), 32);
    }

    /// A RE-CREATION BEGINS UNRESOLVED. A goal made by the re-creating act
    /// gets an unresolved first record in both stores, beside nothing at all;
    /// the same request through the ordinary act is baselined.
    #[tokio::test]
    async fn attention_recreated_goal_begins_unresolved() {
        let scene = Durable::new(true);
        let recreated = scene
            .service
            .recreate_goal(goal_request(
                "a copy made by a migration",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("recreate goal");
        assert_closed_unresolved(&scene, &recreated.attention, &recreated.item);
        let (_, created) = scene.goal("made anew").await;
        assert_eq!(
            record_of(&scene, &created),
            Some(attention_dsl::AttentionWeighingRecord::Baselined)
        );

        let store = Arc::new(MemoryWorkGraphStore::new());
        store.ensure_attention_weighing_ledger().await;
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let recreated = service
            .recreate_goal(goal_request(
                "a copy made by a migration, in memory",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("recreate goal")
            .attention;
        let row = store
            .attention_ledger_row(
                &recreated.work_ref.realm_id,
                &recreated.work_ref.namespace,
                &recreated.binding_id,
            )
            .await
            .expect("a ledger row");
        assert_eq!(row.weighing, unresolved());
    }

    /// AN ITEM OLDER THAN THE LEDGER IS NOT NEW. The ledger's creation records
    /// every item that exists then. A binding created later on such an item
    /// that has no ledger row begins unresolved: missing rows are not proof
    /// that nothing was started. Once that record is reconciled its row
    /// stands, and the next binding of the item reads the rows. An item
    /// created after the ledger begins baselined. The ledger's identity is
    /// kept by a declared restore.
    #[tokio::test]
    async fn attention_binding_on_an_item_older_than_the_ledger_begins_unresolved() {
        let scene = Durable::new(false);
        let (old_item, old_binding) = scene.goal("made before the ledger").await;
        scene.prune(&old_binding);
        scene
            .store
            .ensure_attention_weighing_ledger()
            .expect("the ledger");
        let identity = scene
            .store
            .attention_ledger_head()
            .expect("the head")
            .store_identity;

        let first = scene.bind(&old_item, session_target()).await;
        let old_item = scene.item(&old_item).await;
        assert_closed_unresolved(&scene, &first, &old_item);
        reconcile(&scene, &first, &reconciliation(&first, &old_item, 0))
            .expect("the reconciliation");
        let second = scene.bind(&old_item, session_target()).await;
        assert_eq!(
            record_of(&scene, &second),
            Some(attention_dsl::AttentionWeighingRecord::Baselined),
            "the reconciled row stands for the item's history"
        );

        let (_, new_binding) = scene.goal("made after the ledger").await;
        assert_eq!(
            record_of(&scene, &new_binding),
            Some(attention_dsl::AttentionWeighingRecord::Baselined)
        );

        scene
            .store
            .declare_attention_ledger_restored()
            .expect("the declared restore");
        let head = scene.store.attention_ledger_head().expect("the head");
        assert_eq!(head.store_identity, identity);
        assert_eq!(head.epoch, 2);
    }

    /// The memory store records the same boundary when its ledger is made.
    #[tokio::test]
    async fn attention_memory_store_records_the_items_older_than_its_ledger() {
        let store = Arc::new(MemoryWorkGraphStore::new());
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let old = service
            .create_goal(goal_request(
                "made before the ledger, in memory",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("create goal");
        store.ensure_attention_weighing_ledger().await;
        let state = store.inner.read().await;
        assert!(state.attention_older_items.contains(&super::item_key(
            &old.item.realm_id,
            &old.item.namespace,
            &old.item.id,
        )));
        let rule = |recreated, item_older_than_ledger| {
            super::origin_for_new_binding(
                &old.item,
                1,
                &[],
                &[],
                super::BindingCreation {
                    recreated,
                    item_older_than_ledger,
                },
            )
        };
        assert_eq!(
            rule(false, true),
            attention_dsl::AttentionWeighingOrigin::EarlierStartUnresolved
        );
        assert_eq!(
            rule(true, false),
            attention_dsl::AttentionWeighingOrigin::EarlierStartUnresolved
        );
        assert_eq!(
            rule(false, false),
            attention_dsl::AttentionWeighingOrigin::BindingCreated
        );
    }

    /// A FIRST RECORD OFF ACTIVE IS UNRESOLVED OR NOTHING. A binding that is
    /// paused or was replaced has no record when it is older than the
    /// ledger. The machine gives such a binding an unresolved first record
    /// and refuses it a baselined one: only an Active binding is baselined.
    #[tokio::test]
    async fn attention_first_record_of_a_binding_that_is_not_active_is_unresolved() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("paused before it had a record").await;
        let paused = scene
            .service
            .pause_attention(AttentionPauseRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: binding.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause")
            .attention;
        let (replaced, _) = scene.reassign(&paused, session_target()).await;
        for not_active in [&paused, &replaced] {
            let first = super::mint_first_record(
                not_active,
                item.revision,
                attention_dsl::AttentionWeighingOrigin::EarlierStartUnresolved,
            )
            .expect("an unresolved first record");
            assert_eq!(first.weighing, unresolved());
            assert!(
                matches!(
                    super::mint_first_record(
                        not_active,
                        item.revision,
                        attention_dsl::AttentionWeighingOrigin::BindingCreated,
                    ),
                    Err(WorkGraphError::InvalidTransition(_))
                ),
                "a binding that is not Active is never baselined"
            );
        }
    }

    /// The durable store's decision with the host's switch as given.
    fn decide_with_switch(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        item: &WorkItem,
        offered_starts: u64,
        turn_starts_enabled: bool,
    ) -> AttentionTurnStartDecision {
        scene
            .store
            .decide_attention_turn_start_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                AttentionTurnStartOffer {
                    expected_binding_revision: binding.machine_state.revision,
                    projected_item_revision: item.revision,
                    offered_starts,
                    turn_starts_enabled,
                    handover_target: TARGET.to_string(),
                },
                Utc::now(),
            )
            .expect("decision")
    }

    /// OPT-OUT IS THE MACHINE'S ANSWER. Starting attention turns is opt-in.
    /// With the host's switch off, an owed turn under a live claim of the
    /// target answers "opted out" and writes nothing, not even the claim
    /// bind, before and after a reopen; its twin with the switch on binds
    /// and starts. The switch does not reach back: a mark still records what
    /// is owed while it is off, and a turn that was started before it was
    /// turned off still takes its own completion.
    #[tokio::test]
    async fn attention_turn_start_is_opt_in_and_opt_out_writes_nothing() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("owed while the host has not opted in").await;
        let item = scene.move_item(&item).await;
        let target = WorkOwner::new(binding.target.owner_key().expect("target key"));
        let item = scene.claim(&item, target).await;
        scene
            .mark(&binding)
            .expect("a mark while the switch is off");
        let owed = scene.row(&binding).expect("row");
        assert_eq!(
            owed.weighing.record,
            attention_dsl::AttentionWeighingRecord::NeverWeighed
        );

        for offered in [0, 1] {
            assert_eq!(
                decide_with_switch(&scene, &binding, &item, offered, false),
                AttentionTurnStartDecision::OptedOut
            );
        }
        assert_eq!(
            scene.row(&binding),
            Some(owed.clone()),
            "nothing was written"
        );
        let scene = scene.reopen();
        assert_eq!(
            decide_with_switch(&scene, &binding, &item, 0, false),
            AttentionTurnStartDecision::OptedOut
        );
        assert_eq!(scene.row(&binding), Some(owed), "nothing was written");

        // Its twin: the same record, item, claim and offer with the switch on.
        assert_eq!(
            decide_with_switch(&scene, &binding, &item, 0, true),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let started = scene.row(&binding).expect("row");
        assert_eq!(
            started.weighing.record,
            attention_dsl::AttentionWeighingRecord::Started
        );

        // The switch is turned off again while that turn runs: a decision
        // answers "opted out", and the turn's own completion is accepted.
        assert_eq!(
            decide_with_switch(&scene, &binding, &item, 1, false),
            AttentionTurnStartDecision::OptedOut
        );
        assert_eq!(scene.row(&binding), Some(started));
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion of the turn started before the switch went off");
    }

    /// NO REPLAY. Opening the file, reading its items and bindings, the
    /// rebuild from events and a reopen change no ledger row and start
    /// nothing; a binding the rebuild brings back has its old row.
    #[tokio::test]
    async fn attention_ledger_starts_nothing_on_open_list_rebuild_or_reopen() {
        let scene = Durable::new(true);
        let (item, started) = scene.goal("a started binding").await;
        scene.start_a_turn(&started, &item).await;
        let (owed_item, owed) = scene.goal("an owed binding").await;
        scene.move_item(&owed_item).await;
        scene.mark(&owed).expect("mark");
        let (_, replacement) = scene.reassign(&owed, session_target()).await;
        // The reassignment went through the service. Which first record
        // the replacement gets is decided by who the service says made it,
        // and the rule's own rows say which; this row asks only that it has
        // one, and that nothing below changes it.
        assert!(record_of(&scene, &replacement).is_some());
        let before = scene.ledger_rows();
        assert_eq!(before.len(), 3);

        let scene = scene.reopen();
        for binding in [&started, &owed, &replacement] {
            scene
                .service
                .attention_binding(AttentionBindingRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("binding");
        }
        scene.item(&item).await;
        scene.item(&owed_item).await;
        assert_eq!(scene.ledger_rows(), before);

        scene
            .store
            .rebuild_projection_from_events()
            .expect("rebuild");
        assert_eq!(scene.ledger_rows(), before);

        // A binding that is pruned and then brought back by the rebuild has
        // the row it had.
        scene.prune(&owed);
        assert_eq!(
            scene.ledger_rows(),
            before,
            "a prune leaves the ledger alone"
        );
        scene
            .store
            .rebuild_projection_from_events()
            .expect("rebuild");
        scene
            .service
            .attention_binding(AttentionBindingRequest {
                binding_id: owed.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the rebuild brings the binding back");
        let scene = scene.reopen();
        assert_eq!(scene.ledger_rows(), before);
    }

    /// THE RELEASED DOMAIN IS LEFT ALONE. The ledger is a domain of its own:
    /// the WorkGraph domain's version does not move, the explicit open still
    /// opens the file, the rebuild keeps the ledger, and the ledger's tables
    /// hold no foreign key and no trigger.
    #[tokio::test]
    async fn attention_ledger_leaves_the_released_domain_alone() {
        let scene = Durable::new(true);
        let (_, binding) = scene.goal("beside the released domain").await;
        let row = scene.row(&binding);
        assert!(row.is_some());
        {
            let conn = scene.raw();
            let workgraph: i64 = conn
                .query_row(
                    "SELECT version FROM meerkat_schema WHERE domain = 'workgraph'",
                    [],
                    |row| row.get(0),
                )
                .expect("the released domain's version");
            assert_eq!(workgraph, crate::WORKGRAPH_DOMAIN.supported_version());
            let ledger: i64 = conn
                .query_row(
                    "SELECT version FROM meerkat_schema WHERE domain = 'workgraph-attention-weighing'",
                    [],
                    |row| row.get(0),
                )
                .expect("the ledger's version");
            assert_eq!(ledger, super::ATTENTION_WEIGHING_DOMAIN.supported_version());
            for table in [
                "workgraph_attention_weighing",
                "workgraph_attention_weighing_head",
            ] {
                let foreign_keys: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM pragma_foreign_key_list(?1)",
                        rusqlite::params![table],
                        |row| row.get(0),
                    )
                    .expect("foreign keys");
                assert_eq!(foreign_keys, 0, "{table} holds no foreign key");
            }
            let triggers: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger'",
                    [],
                    |row| row.get(0),
                )
                .expect("triggers");
            assert_eq!(triggers, 0);
        }

        let scene = scene.reopen();
        assert_eq!(scene.row(&binding), row);
        scene
            .store
            .rebuild_projection_from_events()
            .expect("rebuild");
        assert_eq!(scene.row(&binding), row);
        // The ledger is created once: asking again changes nothing.
        scene
            .store
            .ensure_attention_weighing_ledger()
            .expect("the ledger");
        assert_eq!(scene.row(&binding), row);
    }

    /// AN UNRESOLVED RECORD ACROSS A RESTART. It is read back unresolved by a
    /// new store object, and it stays closed whatever the item does.
    #[tokio::test]
    async fn attention_unresolved_record_is_read_back_unresolved_after_reopen_and_starts_nothing() {
        let scene = Durable::new(true);
        let (item, first) = scene.goal("unresolved, then a restart").await;
        let item = scene.start_a_turn(&first, &item).await;
        let (_, replacement) = scene.reassign(&first, session_target()).await;
        let row = scene.row(&replacement).expect("row");
        assert_eq!(row.weighing, unresolved());

        let scene = scene.reopen();
        assert_eq!(scene.row(&replacement), Some(row));
        assert_closed_unresolved(&scene, &replacement, &item);
        let moved = scene.move_item(&item).await;
        assert_closed_unresolved(&scene, &replacement, &moved);
    }

    /// ONE RULE AT A CREATION. A binding created beside an unresolved row of
    /// its item begins unresolved, whatever the row's target and whether its
    /// binding still exists; and the stated limit: an earlier binding that
    /// was pruned and never had a row leaves nothing to read.
    #[tokio::test]
    async fn attention_binding_beside_an_unresolved_row_of_its_item_begins_unresolved() {
        // Beside a paused binding at "started", under the same target.
        let scene = Durable::new(true);
        let target = session_target();
        let (item, first) = scene
            .goal_for(
                "paused at started",
                WorkAttentionMode::Pursue,
                target.clone(),
            )
            .await;
        let item = scene.start_a_turn(&first, &item).await;
        scene
            .service
            .pause_attention(AttentionPauseRequest {
                binding_id: first.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: first.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause");
        let same_target = scene.bind(&item, target).await;
        assert_closed_unresolved(&scene, &same_target, &item);

        // Under another target key.
        let another_key = scene.bind(&item, session_target()).await;
        assert_closed_unresolved(&scene, &another_key, &item);

        // Created while a turn of the item runs normally: unresolved, and it
        // stays so after that turn's own completion. Nothing in this step
        // takes a record out of "unresolved".
        let scene = Durable::new(true);
        let (item, running) = scene.goal("a turn runs").await;
        let item = scene.start_a_turn(&running, &item).await;
        let beside = scene.bind(&item, session_target()).await;
        assert_closed_unresolved(&scene, &beside, &item);
        scene
            .complete(&running, item.revision, 0)
            .expect("the running turn's own completion");
        assert_closed_unresolved(&scene, &beside, &item);

        // An earlier binding pruned, its "started" row left: still read.
        let scene = Durable::new(true);
        let (item, first) = scene.goal("pruned with its row").await;
        let item = scene.start_a_turn(&first, &item).await;
        let (replaced, replacement) = scene.reassign(&first, session_target()).await;
        scene.prune(&replaced);
        scene.prune(&replacement);
        scene.remove_row(&replacement);
        let after_the_prune = scene.bind(&item, session_target()).await;
        assert_closed_unresolved(&scene, &after_the_prune, &item);

        // THE LIMIT. With every earlier binding pruned and no row of the item
        // left, nothing says that a start was ever made: the next binding
        // begins baselined.
        scene.prune(&after_the_prune);
        scene.remove_row(&after_the_prune);
        scene.remove_row(&replaced);
        let unseen = scene.bind(&item, session_target()).await;
        assert_eq!(
            scene.row(&unseen).expect("row").weighing,
            baselined_at(scene.item(&item).await.revision)
        );
    }

    /// THE CLAIM A START WAS MADE UNDER. The start copies the claim the
    /// record is bound to into a member of its own. A started record takes
    /// no claim bind: under a new live claim of the target a decision answers
    /// that a start is outstanding and writes nothing.
    #[tokio::test]
    async fn attention_start_keeps_the_claim_it_was_made_under() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("the claim a start was made under").await;
        let target = WorkOwner::new(binding.target.owner_key().expect("target key"));
        let item = scene.move_item(&item).await;
        let item = scene.claim(&item, target.clone()).await;
        let claimed_at = millis(item.claim.as_ref().expect("claim").claimed_at);
        scene.mark(&binding).expect("mark");
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let started = scene.row(&binding).expect("row");
        assert_eq!(started.weighing.bound_claimed_at_utc_ms, claimed_at);
        assert_eq!(started.weighing.started_claimed_at_utc_ms, claimed_at);

        // The target releases the item and claims it again: a new claim.
        let item = scene.release(&item).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let item = scene.claim(&item, target).await;
        let claimed_again_at = millis(item.claim.as_ref().expect("claim").claimed_at);
        assert_ne!(claimed_again_at, claimed_at);

        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::AlreadyStarted
        );
        assert_eq!(scene.row(&binding), Some(started.clone()));

        // The bind itself, sent straight to the machine for that record and
        // that claim: refused.
        let reading =
            super::weighing_scene(&binding, &item, Some(&started), started.epoch, Utc::now())
                .expect("the reading");
        let bound = super::apply_weighing(&binding, started.weighing, super::bind_input(&reading))
            .map(|(weighing, _)| weighing);
        assert_machine_refused("a claim bind on a started record", &bound);

        // A reopen changes none of it.
        let scene = scene.reopen();
        assert_eq!(scene.row(&binding), Some(started));
    }

    /// NO START BESIDE ANOTHER OWNER'S CLAIM. A record that was never bound
    /// starts nothing while another owner key holds the item, nor on the
    /// target's own claim once its lease has lapsed, observed by nobody. With
    /// the item claimed by nobody the same record starts.
    #[tokio::test]
    async fn attention_turn_start_is_refused_beside_another_owners_claim() {
        // Another owner key holds the item; the record was never bound.
        let mut scene = Scene::new("another owner's claim, never bound").await;
        let marked = scene.mark_at(Utc::now()).await;
        assert_eq!(marked.bound_claimed_at_utc_ms, 0);
        let another = WorkOwner::new(WorkOwnerKey::agent("another").expect("owner key"));
        scene.claim(another, Some(3600)).await;
        let now = scene.claimed_at() + Duration::seconds(1);
        let decision = scene.decide_at(scene.item.revision, 0, now).await;
        assert_eq!(decision, AttentionTurnStartDecision::ClaimLost);
        assert_eq!(scene.weighing().await, marked);
        let direct = scene.start_directly(scene.item.revision, 0, now).await;
        assert_machine_refused("a start beside another owner's claim", &direct);

        // Its twin: the other owner releases, the item is claimed by nobody,
        // and the same record starts.
        scene.release().await;
        let decision = scene.decide_at(scene.item.revision, 0, Utc::now()).await;
        assert_eq!(decision, AttentionTurnStartDecision::Started { starts: 1 });

        // The target's own claim, lapsed and observed by nobody; the record
        // was never bound to it.
        let mut scene = Scene::new("the target's lapsed claim, never bound").await;
        let marked = scene.mark_at(Utc::now()).await;
        assert_eq!(marked.bound_claimed_at_utc_ms, 0);
        scene.claim(scene.target.clone(), Some(3600)).await;
        let lease_end = scene
            .item
            .claim
            .as_ref()
            .expect("claim")
            .lease_expires_at
            .expect("lease end");
        let decision = scene.decide_at(scene.item.revision, 0, lease_end).await;
        assert_eq!(decision, AttentionTurnStartDecision::ClaimLost);
        assert_eq!(scene.weighing().await, marked);
        let direct = scene
            .start_directly(scene.item.revision, 0, lease_end)
            .await;
        assert_machine_refused("a start on the target's lapsed claim", &direct);
        assert!(scene.item.claim.is_some(), "nobody observed the lapse");

        // Another owner's claim, lapsed and observed by nobody. "Held
        // elsewhere" asks no lease: the other owner's claim closes the start
        // until its lapse is observed on the item. That is stricter than a
        // live claim, and it fails closed.
        let mut scene = Scene::new("another owner's lapsed claim").await;
        let marked = scene.mark_at(Utc::now()).await;
        let another = WorkOwner::new(WorkOwnerKey::agent("another").expect("owner key"));
        scene.claim(another, Some(3600)).await;
        let after_the_lease = scene
            .item
            .claim
            .as_ref()
            .expect("claim")
            .lease_expires_at
            .expect("lease end")
            + Duration::seconds(1);
        let decision = scene
            .decide_at(scene.item.revision, 0, after_the_lease)
            .await;
        assert_eq!(decision, AttentionTurnStartDecision::ClaimLost);
        assert_eq!(scene.weighing().await, marked);
        assert!(scene.item.claim.is_some(), "nobody observed the lapse");
    }

    // --- the host's continuity witness ---

    const STATED: attention_dsl::AttentionHandoverDeduplication =
        attention_dsl::AttentionHandoverDeduplication::DurableForTheTarget;
    const NOT_STATED: attention_dsl::AttentionHandoverDeduplication =
        attention_dsl::AttentionHandoverDeduplication::NotStated;

    /// The machine's answer whether `binding`'s attempt `attempt_starts` may
    /// be handed over again to `handover_target`.
    fn attempt(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        attempt_starts: u64,
        handover_target: &str,
        deduplication: attention_dsl::AttentionHandoverDeduplication,
    ) -> attention_dsl::AttentionAttemptVerdict {
        scene
            .store
            .classify_attention_attempt_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                &AttentionAttemptAsk {
                    attempt_starts,
                    handover_target: handover_target.to_string(),
                    deduplication,
                    turn_starts_enabled: true,
                },
                Utc::now(),
            )
            .expect("the attempt's reading")
            .verdict
    }

    /// The durable store's decision as the store answers it, an error
    /// included.
    fn try_decide(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        item: &WorkItem,
        offered_starts: u64,
    ) -> Result<AttentionTurnStartDecision, AttentionLedgerError> {
        scene.store.decide_attention_turn_start_at(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
            AttentionTurnStartOffer {
                expected_binding_revision: binding.machine_state.revision,
                projected_item_revision: item.revision,
                offered_starts,
                turn_starts_enabled: true,
                handover_target: TARGET.to_string(),
            },
            Utc::now(),
        )
    }

    fn head_counts(scene: &Durable) -> (u64, u64) {
        let head = scene.store.attention_ledger_head().expect("the head");
        (head.committed_starts, head.committed_resolutions)
    }

    /// Every file of the store copied aside: what a copy of the state takes.
    fn copy_store_files(scene: &Durable, aside: &std::path::Path) {
        for entry in std::fs::read_dir(scene.dir.path()).expect("the store's directory") {
            let entry = entry.expect("an entry");
            if entry.file_type().expect("a file type").is_file() {
                std::fs::copy(entry.path(), aside.join(entry.file_name())).expect("copy aside");
            }
        }
    }

    /// The copy put back in place of the store's files: nothing of the newer
    /// state stays.
    fn put_store_files_back(scene: &Durable, aside: &std::path::Path) {
        for entry in std::fs::read_dir(scene.dir.path()).expect("the store's directory") {
            let entry = entry.expect("an entry");
            if entry.file_type().expect("a file type").is_file() {
                std::fs::remove_file(entry.path()).expect("remove the newer file");
            }
        }
        for entry in std::fs::read_dir(aside).expect("the copy's directory") {
            let entry = entry.expect("an entry");
            std::fs::copy(entry.path(), scene.dir.path().join(entry.file_name()))
                .expect("put the copy back");
        }
    }

    /// AN ORDINARY RESTART CARRIES ON. While the host's witness carries the
    /// ledger, a turn starts, the process ends, and the next process over
    /// the same file with the same witness reads that very attempt as
    /// outstanding, records its end, and starts the next owed turn under
    /// the next count. The witness is told of each start before and after
    /// the ledger's commit and of each end after it, and its two counts are
    /// the ledger's at every step.
    #[tokio::test]
    async fn attention_turn_starts_across_a_restart_while_the_witness_carries_the_ledger() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("carried across a restart").await;
        let item = scene.start_a_turn(&binding, &item).await;
        assert_eq!(
            scene.witness.calls(),
            "enroll reading intend_start start_committed"
        );
        assert_eq!(scene.witness.counts(), (1, 0));
        assert_eq!(head_counts(&scene), (1, 0));

        let scene = scene.reopen();
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            attention_dsl::AttentionAttemptVerdict::HandOverAgain
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::AlreadyStarted
        );
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion");
        assert_eq!(scene.witness.counts(), (1, 1));
        assert_eq!(head_counts(&scene), (1, 1));
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            attention_dsl::AttentionAttemptVerdict::NotThisAttempt
        );

        let scene = scene.reopen();
        let item = scene.start_a_turn(&binding, &item).await;
        assert_eq!(scene.witness.counts(), (2, 1));
        assert_eq!(head_counts(&scene), (2, 1));
        assert_eq!(
            attempt(&scene, &binding, 2, TARGET, STATED),
            attention_dsl::AttentionAttemptVerdict::HandOverAgain
        );
        // The earlier attempt is not the outstanding one.
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            attention_dsl::AttentionAttemptVerdict::NotThisAttempt
        );
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::AlreadyStarted
        );
    }

    /// A COPY OF THE WHOLE STATE PUT BACK STARTS NOTHING. Every file of the
    /// store is copied after one turn started and ended; a second turn then
    /// starts and ends; the copy is put back and the process starts again,
    /// with no declaration. From inside, the file reads exactly as it did
    /// after the first turn, and its item is owed a turn: the second turn
    /// would start a second time. The witness the host kept counts more than
    /// the ledger does, so the answer is "continuity not carried", for that
    /// binding and for every other of the store, across restarts, and
    /// nothing is written. The way out is the declared restore, which
    /// raises the epoch and sets the witness in place again, and then
    /// the reconciliation of the record.
    #[tokio::test]
    async fn attention_state_put_back_from_a_copy_starts_nothing_until_declared_and_reconciled() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("put back from a copy").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene
            .complete(&binding, item.revision, 0)
            .expect("the first completion");
        let aside = tempfile::tempdir().expect("a place aside");
        copy_store_files(&scene, aside.path());
        let copied_rows = scene.ledger_rows();

        let item = scene.start_a_turn(&binding, &item).await;
        scene
            .complete(&binding, item.revision, 1)
            .expect("the second completion");
        assert_eq!(scene.witness.counts(), (2, 2));
        assert_eq!(head_counts(&scene), (2, 2));

        put_store_files_back(&scene, aside.path());
        let scene = scene.reopen();
        assert_eq!(scene.ledger_rows(), copied_rows);
        assert_eq!(head_counts(&scene), (1, 1));
        // The item as the copy holds it moves: its turn is owed.
        let item = scene.item(&item).await;
        let item = scene.move_item(&item).await;
        let rows = scene.ledger_rows();
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");
        assert_eq!(head_counts(&scene), (1, 1));
        assert_eq!(scene.witness.counts(), (2, 2));

        let scene = scene.reopen();
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        let (other_item, other) = scene.goal("another binding of the same store").await;
        let other_item = scene.move_item(&other_item).await;
        assert_eq!(
            scene.decide(&other, &other_item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );

        let epoch = scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        assert_eq!(epoch, 2);
        assert_eq!(scene.witness.epoch(), Some(2));
        assert_eq!(scene.witness.counts(), (1, 1));
        // The witness carries the ledger again; the record is of the older
        // epoch and starts nothing until it is reconciled.
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::Untrusted
        );
        reconcile(&scene, &binding, &reconciliation(&binding, &item, 1)).expect("reconciled");
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate
        );
        scene.start_a_turn(&binding, &item).await;
        assert_eq!(scene.row(&binding).expect("row").weighing.starts, 2);
    }

    /// A COPY TAKEN BETWEEN A START AND ITS END. Two turns are running when
    /// the store is copied; one ends; the copy is put back. No start was
    /// lost, so the counts of starts are level, and the ended turn's record
    /// reads "started" again. The count of resolutions tells, and it tells
    /// whatever comes first. Here the first act after the put-back is not a
    /// decision but the END of the other turn, which really was still
    /// running: a resolution that the ledger took would bring its count
    /// level with the witness's and hide the lost end. It reads the witness
    /// at the head of its own transaction, the witness unseats itself, and
    /// the machine refuses the resolution: nothing is written and the
    /// counts stay apart. The ended attempt is not handed over again and
    /// nothing starts.
    #[tokio::test]
    async fn attention_state_put_back_to_before_a_completion_is_not_carried_and_stays_so() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended after the copy").await;
        let (other_item, other) = scene.goal("still running at the copy").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let other_item = scene.start_a_turn(&other, &other_item).await;
        let aside = tempfile::tempdir().expect("a place aside");
        copy_store_files(&scene, aside.path());
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion");
        assert_eq!(scene.witness.counts(), (2, 1));

        put_store_files_back(&scene, aside.path());
        let scene = scene.reopen();
        let rows = scene.ledger_rows();
        // No decision and no ask about an attempt comes first.
        let levelling = scene.complete(&other, other_item.revision, 0);
        assert!(
            levelling
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "{levelling:?}"
        );
        assert!(scene.witness.unseated());
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");
        assert_eq!(head_counts(&scene), (2, 0));
        assert_eq!(scene.witness.counts(), (2, 1));
        assert_eq!(
            scene.row(&binding).expect("row").weighing.record,
            attention_dsl::AttentionWeighingRecord::Started
        );
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            attention_dsl::AttentionAttemptVerdict::Closed
        );
        let item = scene.item(&item).await;
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );

        // The same when the ask about the attempt comes first.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended after the copy, asked first").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let aside = tempfile::tempdir().expect("a place aside");
        copy_store_files(&scene, aside.path());
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion");
        put_store_files_back(&scene, aside.path());
        let scene = scene.reopen();
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            attention_dsl::AttentionAttemptVerdict::Closed
        );
        assert!(scene.witness.unseated());
    }

    /// THE START AND THE WITNESS AT EVERY CUT. An intent the witness cannot
    /// make durable records no start. A transaction that fails after the
    /// intent tells the witness, which drops the intent. A commit the
    /// witness cannot record answers an error, so nothing is handed over,
    /// and leaves the record at "started" with the intent pending; after a
    /// restart the next reading settles that intent from the ledger's own
    /// row, the counts are level, and the attempt reads outstanding: it was
    /// started exactly once.
    #[tokio::test]
    async fn attention_start_and_the_witness_agree_at_every_cut() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("cut at every step").await;
        let item = scene.move_item(&item).await;
        let rows = scene.ledger_rows();

        scene.witness.refuse_next("intend_start");
        let refused = try_decide(&scene, &binding, &item, 0);
        assert!(
            matches!(refused, Err(AttentionLedgerError::ContinuityWitness { .. })),
            "{refused:?}"
        );
        assert_eq!(scene.ledger_rows(), rows);
        assert_eq!(head_counts(&scene), (0, 0));
        assert_eq!(scene.witness.pending(), None);

        // The head's write fails after the intent was made.
        scene
            .raw()
            .execute_batch(
                "CREATE TRIGGER the_row_cuts_the_head_write
                 BEFORE UPDATE ON workgraph_attention_weighing_head
                 BEGIN SELECT RAISE(ABORT, 'the row cuts the head write'); END;",
            )
            .expect("the cut");
        let failed = try_decide(&scene, &binding, &item, 0);
        assert!(
            matches!(failed, Err(AttentionLedgerError::Store(_))),
            "{failed:?}"
        );
        scene
            .raw()
            .execute_batch("DROP TRIGGER the_row_cuts_the_head_write;")
            .expect("the cut removed");
        assert_eq!(scene.ledger_rows(), rows);
        assert_eq!(head_counts(&scene), (0, 0));
        assert!(
            scene
                .witness
                .calls()
                .ends_with("intend_start start_not_committed"),
            "{}",
            scene.witness.calls()
        );
        assert_eq!(scene.witness.pending(), None);

        scene.witness.refuse_next("start_committed");
        let unconfirmed = try_decide(&scene, &binding, &item, 0);
        assert!(
            matches!(
                unconfirmed,
                Err(AttentionLedgerError::ContinuityWitness { .. })
            ),
            "{unconfirmed:?}"
        );
        assert_eq!(
            scene.row(&binding).expect("row").weighing.record,
            attention_dsl::AttentionWeighingRecord::Started
        );
        assert_eq!(head_counts(&scene), (1, 0));
        assert_eq!(scene.witness.counts(), (0, 0));
        assert_eq!(
            scene.witness.pending().map(|attempt| attempt.starts),
            Some(1)
        );

        let scene = scene.reopen();
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::AlreadyStarted
        );
        assert_eq!(scene.witness.counts(), (1, 0));
        assert_eq!(scene.witness.pending(), None);
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            attention_dsl::AttentionAttemptVerdict::HandOverAgain
        );
    }

    /// A RESOLUTION IS THE WITNESS HOLDER'S, AND REACHES THE WITNESS. A
    /// completion made through the store that holds the witness is told to
    /// it at once. On an enrolled ledger a completion, a withdrawal and a
    /// reconciliation through a store object that holds no witness (another
    /// process) are refused typed and write nothing. A withdrawal whose
    /// witness write fails stands in the ledger and is not undone; the
    /// witness takes the ledger's higher count at the next decision's
    /// reading, continuity is carried, and the withdrawn turn starts again
    /// under the next count. A store that holds no witness starts nothing.
    #[tokio::test]
    async fn attention_resolutions_are_the_witness_holders_and_reach_the_witness() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended by its own process").await;
        let (other_item, other) = scene.goal("not ended by another process").await;
        let (third_item, third) = scene.goal("withdrawn").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let other_item = scene.start_a_turn(&other, &other_item).await;
        let third_item = scene.start_a_turn(&third, &third_item).await;

        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion");
        assert_eq!(scene.witness.counts(), (3, 1));

        let elsewhere =
            SqliteWorkGraphStore::open(Durable::path(&scene.dir)).expect("open elsewhere");
        let rows = scene.ledger_rows();
        let completed = elsewhere.complete_attention_turn(
            &other.work_ref.realm_id,
            &other.work_ref.namespace,
            &other.binding_id,
            other_item.revision,
            0,
            other_item.revision,
        );
        assert!(
            matches!(completed, Err(AttentionLedgerError::WitnessNotHeld)),
            "{completed:?}"
        );
        let withdrawn = elsewhere.withdraw_attention_turn_start(
            &other.work_ref.realm_id,
            &other.work_ref.namespace,
            &other.binding_id,
            other_item.revision,
            0,
        );
        assert!(
            matches!(withdrawn, Err(AttentionLedgerError::WitnessNotHeld)),
            "{withdrawn:?}"
        );
        let reconciled = elsewhere.reconcile_attention_weighing_at(
            &other.work_ref.realm_id,
            &other.work_ref.namespace,
            &other.binding_id,
            &reconciliation(&other, &other_item, 1),
            Utc::now(),
        );
        assert!(
            matches!(reconciled, Err(AttentionLedgerError::WitnessNotHeld)),
            "{reconciled:?}"
        );
        // Nor does that handle learn whether the attempt may be handed over
        // again: it could not record the turn's end, so it runs none.
        let asked = elsewhere.classify_attention_attempt_at(
            &other.work_ref.realm_id,
            &other.work_ref.namespace,
            &other.binding_id,
            &AttentionAttemptAsk {
                attempt_starts: 1,
                handover_target: TARGET.to_string(),
                deduplication: STATED,
                turn_starts_enabled: true,
            },
            Utc::now(),
        );
        assert!(
            matches!(asked, Err(AttentionLedgerError::WitnessNotHeld)),
            "{asked:?}"
        );
        // A handle that holds the witness of ANOTHER ledger resolves nothing
        // either: the machine takes a resolution only while the witness it
        // was handed carries this ledger.
        let misplaced = Arc::new(KeptWitness::default());
        misplaced.seat_on(&AttentionLedgerHeadFacts {
            store_identity: "another ledger".to_string(),
            ..scene.store.attention_ledger_head().expect("the head")
        });
        let beside = SqliteWorkGraphStore::open(Durable::path(&scene.dir)).expect("open beside");
        beside
            .hold_attention_continuity_witness(misplaced.clone())
            .expect("the handle takes a witness");
        let completed = beside.complete_attention_turn(
            &other.work_ref.realm_id,
            &other.work_ref.namespace,
            &other.binding_id,
            other_item.revision,
            0,
            other_item.revision,
        );
        assert!(
            completed
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "{completed:?}"
        );
        assert_eq!(
            misplaced.counts(),
            (3, 1),
            "the other witness was told nothing"
        );
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");
        assert_eq!(head_counts(&scene), (3, 1));
        assert!(receipts(&scene).is_empty());
        scene
            .complete(&other, other_item.revision, 0)
            .expect("the completion by the witness holder");
        assert_eq!(scene.witness.counts(), (3, 2));

        scene.witness.refuse_next("resolutions_committed");
        scene
            .store
            .withdraw_attention_turn_start(
                &third.work_ref.realm_id,
                &third.work_ref.namespace,
                &third.binding_id,
                third_item.revision,
                0,
            )
            .expect("the withdrawal stands");
        assert_eq!(scene.witness.counts(), (3, 2));
        assert_eq!(head_counts(&scene), (3, 3));

        assert_eq!(
            scene.decide(&third, &third_item, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
        assert_eq!(scene.witness.counts(), (4, 3));
        assert!(!scene.witness.unseated());

        let item = scene.move_item(&item).await;
        let rows = scene.ledger_rows();
        let decision = elsewhere
            .decide_attention_turn_start_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                AttentionTurnStartOffer {
                    expected_binding_revision: binding.machine_state.revision,
                    projected_item_revision: item.revision,
                    offered_starts: 1,
                    turn_starts_enabled: true,
                    handover_target: TARGET.to_string(),
                },
                Utc::now(),
            )
            .expect("decision");
        assert_eq!(decision, AttentionTurnStartDecision::ContinuityNotCarried);
        assert_eq!(scene.ledger_rows(), rows);
    }

    /// THE DECLARED RESTORE SEATS THE WITNESS AGAIN, OR NOTHING STARTS. A
    /// declared restore whose witness cannot be seated answers an error; the
    /// epoch is raised all the same, the witness is of the older epoch and
    /// nothing starts. Declared again, the witness is seated at the new
    /// epoch, the record is of an older one, and a reconciliation carries
    /// it; then a turn starts.
    #[tokio::test]
    async fn attention_declared_restore_seats_the_witness_again_or_nothing_starts() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("declared").await;
        let item = scene.move_item(&item).await;

        scene.witness.refuse_next("reseat");
        let refused = scene.store.declare_attention_weighing_restored();
        assert!(
            matches!(refused, Err(AttentionLedgerError::ContinuityWitness { .. })),
            "{refused:?}"
        );
        assert_eq!(
            scene.store.attention_ledger_head().expect("the head").epoch,
            2
        );
        assert_eq!(scene.witness.epoch(), Some(1));
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );

        assert_eq!(
            scene
                .store
                .declare_attention_ledger_restored()
                .expect("declared again"),
            Some(3)
        );
        assert_eq!(scene.witness.epoch(), Some(3));
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::Untrusted
        );
        reconcile(&scene, &binding, &reconciliation(&binding, &item, 0)).expect("reconciled");
        scene.start_a_turn(&binding, &item).await;
        assert_eq!(scene.witness.counts(), (1, 1));
        assert_eq!(head_counts(&scene), (1, 1));
    }

    /// CONTINUITY IS THE MACHINE'S COMPARISON OF SIX RAW VALUES. The store
    /// hands the machine whether the witness names the ledger, the
    /// witness's epoch and two counts and the ledger's own two counts. The
    /// machine calls the turn owed only when the witness names the ledger,
    /// is of its epoch and both counts are level; every other combination
    /// answers "continuity not carried" and the start has no arm. With the
    /// host's switch off the answer is "opted out" before continuity is
    /// asked. A reading that asked no witness is not carried.
    #[tokio::test]
    async fn attention_continuity_is_the_machines_comparison_of_six_raw_values() {
        let scene = Scene::new("six raw values").await;
        let reading = scene
            .store
            .inner
            .read()
            .await
            .weighing_reading(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                Utc::now(),
            )
            .expect("the reading");
        let epoch = reading.ledger_epoch;
        let observed = |names_ledger: bool, witness_epoch: u64, counts: [u64; 4]| {
            reading
                .scene
                .clone()
                .with_continuity(ContinuityObservation {
                    reading: AttentionContinuityReading {
                        names_ledger,
                        epoch: witness_epoch,
                        starts: counts[0],
                        resolutions: counts[2],
                        announcement_outstanding: false,
                    },
                    ledger_starts: counts[1],
                    ledger_resolutions: counts[3],
                })
                .expect("the continuity's answer")
        };
        let verdict = |scene: &super::WeighingScene, enabled: bool| {
            super::classify_weighing(scene, scene.weighing, enabled).expect("the verdict")
        };
        let offer = scene.offer(scene.item.revision, 0);

        let carried = observed(true, epoch, [3, 3, 2, 2]);
        assert_eq!(
            verdict(&carried, true),
            attention_dsl::AttentionWeighingVerdict::Owed
        );
        assert!(
            super::apply_weighing(
                &scene.binding,
                carried.weighing,
                super::start_input(&carried, &offer)
            )
            .is_ok()
        );

        for (case, not_carried) in [
            ("it names no ledger", observed(false, epoch, [3, 3, 2, 2])),
            ("of a later epoch", observed(true, epoch + 1, [3, 3, 2, 2])),
            (
                "of an earlier epoch",
                observed(true, epoch - 1, [3, 3, 2, 2]),
            ),
            ("ahead in starts", observed(true, epoch, [4, 3, 2, 2])),
            ("behind in starts", observed(true, epoch, [2, 3, 2, 2])),
            ("ahead in resolutions", observed(true, epoch, [3, 3, 3, 2])),
            ("behind in resolutions", observed(true, epoch, [3, 3, 1, 2])),
        ] {
            assert_eq!(
                verdict(&not_carried, true),
                attention_dsl::AttentionWeighingVerdict::ContinuityNotCarried,
                "{case}"
            );
            assert!(
                super::apply_weighing(
                    &scene.binding,
                    not_carried.weighing,
                    super::start_input(&not_carried, &offer)
                )
                .is_err(),
                "{case}: the start has no arm"
            );
            assert_eq!(
                verdict(&not_carried, false),
                attention_dsl::AttentionWeighingVerdict::OptedOut,
                "{case}"
            );
        }

        assert_eq!(
            verdict(&reading.scene, true),
            attention_dsl::AttentionWeighingVerdict::ContinuityNotCarried
        );
        assert_eq!(
            verdict(
                &reading
                    .scene
                    .clone()
                    .assuming_continuity()
                    .expect("the continuity's answer"),
                true
            ),
            attention_dsl::AttentionWeighingVerdict::Owed
        );
    }

    /// THE MEMORY STORE AND ITS WITNESS. The memory store reads the witness
    /// it holds under its one lock and tells it of a start and of an end as
    /// the durable store does. A store that holds a witness seated on
    /// another ledger, one that holds an unseated witness and one that
    /// holds none start nothing. The declared restore sets in place the
    /// witness the store holds.
    #[tokio::test]
    async fn attention_memory_store_starts_only_while_its_witness_carries_its_ledger() {
        let mut scene = Scene::new("the memory store's witness").await;
        assert_eq!(
            scene.decide_at(scene.item.revision, 0, Utc::now()).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        assert_eq!(
            scene.witness.calls(),
            "enroll reading intend_start start_committed"
        );
        assert_eq!(
            scene
                .store
                .classify_attention_attempt(
                    &scene.item.realm_id,
                    &scene.item.namespace,
                    &scene.binding.binding_id,
                    &AttentionAttemptAsk {
                        attempt_starts: 1,
                        handover_target: TARGET.to_string(),
                        deduplication: STATED,
                        turn_starts_enabled: true,
                    },
                )
                .await
                .expect("the attempt's reading")
                .verdict,
            attention_dsl::AttentionAttemptVerdict::HandOverAgain
        );
        scene
            .complete(scene.item.revision, 0)
            .await
            .expect("the completion");
        assert_eq!(scene.witness.counts(), (1, 1));
        let head = scene.store.attention_ledger_head().await.expect("the head");
        assert_eq!((head.committed_starts, head.committed_resolutions), (1, 1));

        scene.move_item().await;
        let elsewhere = Arc::new(KeptWitness::default());
        elsewhere.seat_on(&AttentionLedgerHeadFacts {
            store_identity: "another ledger".to_string(),
            ..head.clone()
        });
        scene
            .store
            .hold_attention_continuity_witness(elsewhere.clone())
            .await;
        assert_eq!(
            scene.decide_at(scene.item.revision, 1, Utc::now()).await,
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        scene
            .store
            .hold_attention_continuity_witness(Arc::new(KeptWitness::default()))
            .await;
        assert_eq!(
            scene.decide_at(scene.item.revision, 1, Utc::now()).await,
            AttentionTurnStartDecision::ContinuityNotCarried
        );

        scene
            .store
            .hold_attention_continuity_witness(elsewhere.clone())
            .await;
        scene
            .store
            .declare_attention_weighing_restored()
            .await
            .expect("the declared restore");
        assert_eq!(elsewhere.epoch(), Some(head.epoch + 1));
        assert!(
            scene
                .store
                .inner
                .read()
                .await
                .attention_older_items
                .contains(&super::item_key(
                    &scene.item.realm_id,
                    &scene.item.namespace,
                    &scene.item.id
                )),
            "the declared restore puts every item behind the boundary"
        );
        assert_eq!(
            scene.decide_at(scene.item.revision, 1, Utc::now()).await,
            AttentionTurnStartDecision::Untrusted
        );

        let bare = Arc::new(MemoryWorkGraphStore::new());
        assert_eq!(
            bare.ensure_attention_weighing_ledger().await,
            AttentionLedgerCreation::CreatedClosed {
                witness_refusal: None
            }
        );
        let service = WorkGraphService::with_scope(bare.clone(), "realm", WorkNamespace::default());
        let goal = service
            .create_goal(goal_request(
                "a store that holds no witness",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("create goal");
        let decision = bare
            .decide_attention_turn_start(
                &goal.item.realm_id,
                &goal.item.namespace,
                &goal.attention.binding_id,
                AttentionTurnStartOffer {
                    expected_binding_revision: goal.attention.machine_state.revision,
                    projected_item_revision: goal.item.revision,
                    offered_starts: 0,
                    turn_starts_enabled: true,
                    handover_target: TARGET.to_string(),
                },
            )
            .await
            .expect("decision");
        assert_eq!(decision, AttentionTurnStartDecision::ContinuityNotCarried);
    }
    /// A LEDGER IS ENROLLED BY ITS CREATION, AND BY NOTHING ELSE BUT A
    /// DECLARED RESTORE. The creation mints the identity, enrolls the
    /// witness its store holds and commits the head with that fact, in one
    /// act. A ledger created by a store that holds no witness is closed. A
    /// ledger that exists is never enrolled by a later creation call,
    /// whatever its counts: not when a witness comes to a ledger created
    /// without one, and not when the witness of an enrolled ledger with no
    /// start is lost and an empty one stands in its place. A witness of an
    /// established ledger refuses the enrollment of a new one, which is then
    /// created closed. A witness left by a creation that was cut is taken
    /// over by the next creation. A file that holds ledger rows and lost its
    /// head gets a closed head of a later epoch. The declared restore opens
    /// each closed ledger; the records then wait for their reconciliation.
    #[tokio::test]
    async fn attention_ledger_is_enrolled_by_its_creation_or_by_a_declared_restore_only() {
        // The creation enrolls.
        let scene = Durable::new(true);
        assert_eq!(scene.witness.calls(), "enroll");
        let head = scene.store.attention_ledger_head().expect("the head");
        assert!(head.enrolled);
        assert_eq!((head.epoch, scene.witness.epoch()), (1, Some(1)));
        assert_eq!(
            scene
                .store
                .ensure_attention_weighing_ledger()
                .expect("asked again"),
            AttentionLedgerCreation::Existed
        );
        assert_eq!(scene.witness.calls(), "enroll");

        // That ledger's witness is lost before anything started: an empty
        // one in its place is not enrolled, and nothing starts.
        let (item, binding) = scene.goal("its witness lost before any start").await;
        let item = scene.move_item(&item).await;
        let Durable { dir, .. } = scene;
        let scene = Durable::over(dir, Arc::new(KeptWitness::default()));
        assert_eq!(
            scene
                .store
                .ensure_attention_weighing_ledger()
                .expect("asked again"),
            AttentionLedgerCreation::Existed
        );
        assert_eq!(head_counts(&scene), (0, 0));
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        assert_eq!(scene.witness.calls(), "reading");
        // The declared restore binds the witness this store holds.
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::Untrusted
        );
        reconcile(&scene, &binding, &reconciliation(&binding, &item, 0)).expect("reconciled");
        scene.start_a_turn(&binding, &item).await;

        // A store that holds no witness creates its ledger closed; a
        // witness that comes later is not enrolled by a creation call.
        let dir = tempfile::tempdir().expect("temporary directory");
        let bare = SqliteWorkGraphStore::open(Durable::path(&dir)).expect("open");
        assert_eq!(
            bare.ensure_attention_weighing_ledger().expect("the ledger"),
            AttentionLedgerCreation::CreatedClosed {
                witness_refusal: None
            }
        );
        assert!(!bare.attention_ledger_head().expect("the head").enrolled);
        drop(bare);
        let scene = Durable::over(dir, Arc::new(KeptWitness::default()));
        assert_eq!(
            scene
                .store
                .ensure_attention_weighing_ledger()
                .expect("asked again"),
            AttentionLedgerCreation::Existed
        );
        let (item, binding) = scene.goal("on a ledger created closed").await;
        let item = scene.move_item(&item).await;
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        assert!(
            scene
                .store
                .attention_ledger_head()
                .expect("the head")
                .enrolled
        );
        reconcile(&scene, &binding, &reconciliation(&binding, &item, 0)).expect("reconciled");
        scene.start_a_turn(&binding, &item).await;

        // A witness of an established ledger refuses a new ledger.
        let established = Arc::new(KeptWitness::default());
        established.seat_on(&AttentionLedgerHeadFacts {
            store_identity: "an established ledger".to_string(),
            epoch: 1,
            committed_starts: 1,
            committed_resolutions: 0,
            enrolled: true,
        });
        let scene = Durable::over(
            tempfile::tempdir().expect("temporary directory"),
            established,
        );
        let created = scene
            .store
            .ensure_attention_weighing_ledger()
            .expect("the ledger");
        assert!(
            matches!(
                created,
                AttentionLedgerCreation::CreatedClosed {
                    witness_refusal: Some(_)
                }
            ),
            "{created:?}"
        );
        assert!(
            !scene
                .store
                .attention_ledger_head()
                .expect("the head")
                .enrolled
        );
        let (item, binding) = scene.goal("beside an established witness").await;
        let item = scene.move_item(&item).await;
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );

        // A creation that was cut after the witness's enrollment and before
        // the ledger's commit: the next creation takes the witness over.
        let cut = Arc::new(KeptWitness::default());
        cut.enroll("a ledger that was never committed")
            .expect("the cut creation's enrollment");
        let scene = Durable::over(tempfile::tempdir().expect("temporary directory"), cut);
        assert_eq!(
            scene
                .store
                .ensure_attention_weighing_ledger()
                .expect("the ledger"),
            AttentionLedgerCreation::CreatedEnrolled
        );
        let (item, binding) = scene.goal("after a cut creation").await;
        scene.start_a_turn(&binding, &item).await;

        // A file that holds ledger rows and lost its head.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its head lost").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene
            .raw()
            .execute("DELETE FROM workgraph_attention_weighing_head", [])
            .expect("the head removed");
        let scene = scene.reopen();
        assert!(matches!(
            scene.store.attention_ledger_head(),
            Err(AttentionLedgerError::NoLedger)
        ));
        let created = scene
            .store
            .ensure_attention_weighing_ledger()
            .expect("the ledger");
        assert!(
            matches!(
                created,
                AttentionLedgerCreation::CreatedClosed {
                    witness_refusal: Some(_)
                }
            ),
            "{created:?}"
        );
        let head = scene.store.attention_ledger_head().expect("the head");
        assert_eq!((head.epoch, head.enrolled), (2, false));
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
    }

    /// THE SAME ATTEMPT IS HANDED OVER AGAIN ONLY TO ITS RECORDED TARGET AND
    /// ONLY ON A STATED DE-DUPLICATION. A start is recorded with the target
    /// the turn is handed to. Asked for that attempt, the machine answers
    /// "hand over again" for the same target when the caller states a
    /// de-duplication that holds for it; "do not resubmit" when it states
    /// none; "another target" for any other target and for none; "not this
    /// attempt" for another count and with the host's switch off. No answer
    /// writes anything and none records a start, in the process that
    /// started the turn and after a restart. An attempt left at "another
    /// target" is resolved by its reconciliation. A start recorded with no
    /// target is never handed over again.
    #[tokio::test]
    async fn attention_attempt_is_handed_over_again_only_to_its_target_on_a_stated_deduplication() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("handed over, perhaps").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let rows = scene.ledger_rows();
        let counts = head_counts(&scene);
        let scene = scene.reopen();

        use attention_dsl::AttentionAttemptVerdict as Verdict;
        for (case, target, deduplication, starts, expected) in [
            (
                "the target, stated",
                TARGET,
                STATED,
                1,
                Verdict::HandOverAgain,
            ),
            (
                "the target, not stated",
                TARGET,
                NOT_STATED,
                1,
                Verdict::DoNotResubmit,
            ),
            (
                "another target",
                "another session",
                STATED,
                1,
                Verdict::AnotherTarget,
            ),
            (
                "another target, not stated",
                "another session",
                NOT_STATED,
                1,
                Verdict::AnotherTarget,
            ),
            ("no target", "", STATED, 1, Verdict::AnotherTarget),
            (
                "a count that was never reached",
                TARGET,
                STATED,
                2,
                Verdict::NotThisAttempt,
            ),
            ("no attempt", TARGET, STATED, 0, Verdict::NotThisAttempt),
        ] {
            assert_eq!(
                attempt(&scene, &binding, starts, target, deduplication),
                expected,
                "{case}"
            );
        }
        let opted_out = scene
            .store
            .classify_attention_attempt_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                &AttentionAttemptAsk {
                    attempt_starts: 1,
                    handover_target: TARGET.to_string(),
                    deduplication: STATED,
                    turn_starts_enabled: false,
                },
                Utc::now(),
            )
            .expect("the attempt's reading");
        assert_eq!(opted_out.verdict, Verdict::Closed);
        // The reading carries the attempt's own values.
        assert_eq!(
            (
                opted_out.weighing.starts,
                opted_out.weighing.weighed_item_revision
            ),
            (1, item.revision)
        );
        assert_eq!(scene.ledger_rows(), rows, "no answer writes anything");
        assert_eq!(head_counts(&scene), counts);
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::AlreadyStarted
        );

        // Left at "another target", the attempt is resolved by its
        // reconciliation and is then nobody's to hand over.
        reconcile(&scene, &binding, &reconciliation(&binding, &item, 1)).expect("reconciled");
        assert_eq!(
            attempt(&scene, &binding, 1, "another session", STATED),
            Verdict::NotThisAttempt
        );
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            Verdict::NotThisAttempt
        );

        // The next start is recorded for the target it names, not the last.
        let item = scene.move_item(&item).await;
        let started = scene
            .store
            .decide_attention_turn_start_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                AttentionTurnStartOffer {
                    expected_binding_revision: binding.machine_state.revision,
                    projected_item_revision: item.revision,
                    offered_starts: 1,
                    turn_starts_enabled: true,
                    handover_target: "another session".to_string(),
                },
                Utc::now(),
            )
            .expect("decision");
        assert_eq!(started, AttentionTurnStartDecision::Started { starts: 2 });
        assert_eq!(
            attempt(&scene, &binding, 2, "another session", STATED),
            Verdict::HandOverAgain
        );
        assert_eq!(
            attempt(&scene, &binding, 2, TARGET, STATED),
            Verdict::AnotherTarget
        );

        // A start recorded with no target.
        let (other_item, other) = scene.goal("started for nobody").await;
        let other_item = scene.move_item(&other_item).await;
        let started = scene
            .store
            .decide_attention_turn_start_at(
                &other.work_ref.realm_id,
                &other.work_ref.namespace,
                &other.binding_id,
                AttentionTurnStartOffer {
                    expected_binding_revision: other.machine_state.revision,
                    projected_item_revision: other_item.revision,
                    offered_starts: 0,
                    turn_starts_enabled: true,
                    handover_target: String::new(),
                },
                Utc::now(),
            )
            .expect("decision");
        assert_eq!(started, AttentionTurnStartDecision::Started { starts: 1 });
        assert_eq!(
            attempt(&scene, &other, 1, "", STATED),
            Verdict::AnotherTarget
        );
        assert_eq!(
            attempt(&scene, &other, 1, TARGET, STATED),
            Verdict::AnotherTarget
        );
    }
    /// OPTED OUT IS THE MACHINE'S ANSWER WITH NO LEDGER TOO. A store with no
    /// ledger and the host's switch off answers the machine's "opted out"
    /// for an Active binding, and neither reads nor writes a ledger: none
    /// exists afterwards. With the switch on, a store with no ledger
    /// answers the store's own `NoLedger`. Both stores.
    #[tokio::test]
    async fn attention_decision_with_no_ledger_is_opted_out_while_the_switch_is_off() {
        let scene = Durable::new(false);
        let (item, binding) = scene.goal("no ledger in the file").await;
        let item = scene.move_item(&item).await;
        assert_eq!(
            decide_with_switch(&scene, &binding, &item, 0, false),
            AttentionTurnStartDecision::OptedOut
        );
        assert!(matches!(
            scene.store.attention_ledger_head(),
            Err(AttentionLedgerError::NoLedger)
        ));
        let switched_on = try_decide(&scene, &binding, &item, 0);
        assert!(
            matches!(switched_on, Err(AttentionLedgerError::NoLedger)),
            "{switched_on:?}"
        );

        let store = Arc::new(MemoryWorkGraphStore::new());
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let goal = service
            .create_goal(goal_request(
                "no ledger in the memory store",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("create goal");
        let offer = |turn_starts_enabled: bool| AttentionTurnStartOffer {
            expected_binding_revision: goal.attention.machine_state.revision,
            projected_item_revision: goal.item.revision,
            offered_starts: 0,
            turn_starts_enabled,
            handover_target: TARGET.to_string(),
        };
        let switched_off = store
            .decide_attention_turn_start(
                &goal.item.realm_id,
                &goal.item.namespace,
                &goal.attention.binding_id,
                offer(false),
            )
            .await
            .expect("decision");
        assert_eq!(switched_off, AttentionTurnStartDecision::OptedOut);
        assert!(store.attention_ledger_head().await.is_none());
        let switched_on = store
            .decide_attention_turn_start(
                &goal.item.realm_id,
                &goal.item.namespace,
                &goal.attention.binding_id,
                offer(true),
            )
            .await;
        assert!(
            matches!(switched_on, Err(AttentionLedgerError::NoLedger)),
            "{switched_on:?}"
        );
    }

    /// A DECLARED RESTORE PUTS EVERY ITEM BEHIND THE BOUNDARY. An item made
    /// after the ledger whose binding and record are gone begins baselined
    /// at its next binding: nothing says anything was started on it. After
    /// a declared restore the same file state begins unresolved: the copy
    /// that was put back may have lost that item's records, and missing rows
    /// are not proof. An item made after the declared restore is new.
    #[tokio::test]
    async fn attention_declared_restore_puts_every_item_behind_the_boundary() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("made after the ledger").await;
        scene.remove_row(&binding);
        scene.prune(&binding);
        let again = scene.bind(&item, session_target()).await;
        assert_eq!(
            record_of(&scene, &again),
            Some(attention_dsl::AttentionWeighingRecord::Baselined)
        );

        let scene = Durable::new(true);
        let (item, binding) = scene
            .goal("made after the ledger, in a copy put back")
            .await;
        scene.remove_row(&binding);
        scene.prune(&binding);
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        let again = scene.bind(&item, session_target()).await;
        assert_closed_unresolved(&scene, &again, &item);
        let (_, made_after) = scene.goal("made after the declared restore").await;
        assert_eq!(
            record_of(&scene, &made_after),
            Some(attention_dsl::AttentionWeighingRecord::Baselined)
        );
    }

    /// A RE-CREATED ITEM IS BEHIND THE BOUNDARY WHATEVER BECOMES OF ITS ROW.
    /// The re-creation is not kept in the first row alone: when that row and
    /// its binding are gone, the next binding of the re-created item still
    /// begins unresolved.
    #[tokio::test]
    async fn attention_recreated_item_is_behind_the_boundary_whatever_becomes_of_its_row() {
        let scene = Durable::new(true);
        let recreated = scene
            .service
            .recreate_goal(goal_request(
                "re-created, its row lost",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("recreate goal");
        scene.remove_row(&recreated.attention);
        scene.prune(&recreated.attention);
        let again = scene.bind(&recreated.item, session_target()).await;
        assert_closed_unresolved(&scene, &again, &recreated.item);
    }
    /// A RESOLUTION AND THE WITNESS AT EVERY CUT. An announcement the
    /// witness cannot make durable records no resolution. A transaction
    /// that fails after the announcement withdraws it while the transaction
    /// is still held, and continuity stays carried. A commit whose count the
    /// witness could not write is healed at the next reading when the state
    /// is as the ledger left it. A process that dies between the
    /// announcement and the ledger's commit leaves an announced resolution
    /// the ledger does not hold: the witness unseats itself and nothing
    /// starts and nothing is resolved until a declared restore.
    ///
    /// And the combination that must never read as carried: the resolution
    /// committed, the witness's count not written, the state put back to
    /// before the resolution, no reading in between. The file reads as it
    /// did while the turn ran, and both pairs of counts are level. The
    /// announcement tells: the attempt is not handed over again, nothing
    /// starts, and the way out is the declared restore and the
    /// reconciliation.
    #[tokio::test]
    async fn attention_resolution_and_the_witness_agree_at_every_cut() {
        use attention_dsl::AttentionAttemptVerdict as Verdict;
        const CUT: &str = "CREATE TRIGGER the_row_cuts_the_head_write
             BEFORE UPDATE ON workgraph_attention_weighing_head
             BEGIN SELECT RAISE(ABORT, 'the row cuts the head write'); END;";
        const CUT_REMOVED: &str = "DROP TRIGGER the_row_cuts_the_head_write;";

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended at every cut").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let rows = scene.ledger_rows();

        scene.witness.refuse_next("intend_resolution");
        let refused = scene.complete(&binding, item.revision, 0);
        assert!(
            matches!(refused, Err(AttentionLedgerError::ContinuityWitness { .. })),
            "{refused:?}"
        );
        assert_eq!(scene.ledger_rows(), rows);
        assert_eq!(head_counts(&scene), (1, 0));

        scene.raw().execute_batch(CUT).expect("the cut");
        let failed = scene.complete(&binding, item.revision, 0);
        assert!(
            matches!(failed, Err(AttentionLedgerError::Store(_))),
            "{failed:?}"
        );
        scene
            .raw()
            .execute_batch(CUT_REMOVED)
            .expect("the cut removed");
        assert_eq!(scene.ledger_rows(), rows);
        assert!(
            scene
                .witness
                .calls()
                .ends_with("intend_resolution resolution_not_committed"),
            "{}",
            scene.witness.calls()
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::AlreadyStarted
        );
        assert!(!scene.witness.unseated());

        scene.witness.refuse_next("resolutions_committed");
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion stands");
        assert_eq!(scene.witness.counts(), (1, 0));
        assert_eq!(head_counts(&scene), (1, 1));
        let scene = scene.reopen();
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate
        );
        assert_eq!(scene.witness.counts(), (1, 1));
        assert!(!scene.witness.unseated());

        // The process dies between the announcement and the commit.
        let item = scene.start_a_turn(&binding, &item).await;
        scene.raw().execute_batch(CUT).expect("the cut");
        scene.witness.refuse_next("resolution_not_committed");
        let died = scene.complete(&binding, item.revision, 1);
        assert!(
            matches!(died, Err(AttentionLedgerError::Store(_))),
            "{died:?}"
        );
        scene
            .raw()
            .execute_batch(CUT_REMOVED)
            .expect("the cut removed");
        let scene = scene.reopen();
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        assert!(scene.witness.unseated());
        // A closed store records no resolution: the turn's end is refused,
        // and the record waits for the reconciliation after the declared
        // restore, as every record does then.
        let closed = scene.complete(&binding, item.revision, 1);
        assert!(
            closed
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "{closed:?}"
        );
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        assert_eq!(
            scene.decide(&binding, &item, 2),
            AttentionTurnStartDecision::Untrusted
        );

        // Committed, the count not written, the state put back to before the
        // resolution, no reading in between.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended, its count cut, the state put back").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let aside = tempfile::tempdir().expect("a place aside");
        copy_store_files(&scene, aside.path());
        scene.witness.refuse_next("resolutions_committed");
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion");
        assert_eq!(head_counts(&scene), (1, 1));
        assert_eq!(
            scene.witness.counts(),
            (1, 0),
            "the witness never counted it"
        );
        put_store_files_back(&scene, aside.path());
        let scene = scene.reopen();
        assert_eq!(head_counts(&scene), (1, 0));
        assert_eq!(scene.witness.counts(), (1, 0), "both pairs are level");
        assert_eq!(
            record_of(&scene, &binding),
            Some(attention_dsl::AttentionWeighingRecord::Started)
        );
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            Verdict::Closed,
            "the ended turn is not handed over again"
        );
        assert!(scene.witness.unseated());
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        assert_eq!(
            attempt(&scene, &binding, 1, TARGET, STATED),
            Verdict::Closed,
            "a record of another epoch says nothing about the attempt"
        );
        reconcile(&scene, &binding, &reconciliation(&binding, &item, 1)).expect("reconciled");
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate
        );
    }
    /// "HAND OVER AGAIN" IS NEVER ANSWERED BESIDE A LOST CLAIM. When the
    /// first hand-over never arrived, handing the attempt over again is the
    /// turn's real start. A turn is started under the target's live claim
    /// and its record is bound to it. While the claim is not lost, the
    /// attempt may be handed over again. Once the target released the item,
    /// and while another owner holds it, the answer is "claim lost" whatever
    /// target is offered and whatever is stated; nothing is handed over,
    /// the record stays started, and its reconciliation resolves it. The
    /// test is the weighing's own: a target that takes a claim after a
    /// start made with none has lost nothing.
    #[tokio::test]
    async fn attention_attempt_is_not_handed_over_again_beside_a_claim_that_no_longer_stands() {
        use attention_dsl::AttentionAttemptVerdict as Verdict;
        async fn asked(
            scene: &Scene,
            handover_target: &str,
            deduplication: attention_dsl::AttentionHandoverDeduplication,
        ) -> Verdict {
            scene
                .store
                .classify_attention_attempt(
                    &scene.item.realm_id,
                    &scene.item.namespace,
                    &scene.binding.binding_id,
                    &AttentionAttemptAsk {
                        attempt_starts: 1,
                        handover_target: handover_target.to_string(),
                        deduplication,
                        turn_starts_enabled: true,
                    },
                )
                .await
                .expect("the attempt's reading")
                .verdict
        }

        let mut scene = Scene::new("handed over, perhaps, under a claim").await;
        scene.claim(scene.target.clone(), None).await;
        assert_eq!(
            scene.decide_at(scene.item.revision, 0, Utc::now()).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        assert_ne!(scene.weighing().await.started_claimed_at_utc_ms, 0);
        assert_eq!(asked(&scene, TARGET, STATED).await, Verdict::HandOverAgain);
        assert_eq!(
            asked(&scene, TARGET, NOT_STATED).await,
            Verdict::DoNotResubmit
        );
        assert_eq!(
            asked(&scene, "another session", STATED).await,
            Verdict::AnotherTarget
        );

        // The target released the item.
        scene.release().await;
        assert_eq!(asked(&scene, TARGET, STATED).await, Verdict::ClaimLost);
        assert_eq!(asked(&scene, TARGET, NOT_STATED).await, Verdict::ClaimLost);
        assert_eq!(
            asked(&scene, "another session", STATED).await,
            Verdict::ClaimLost
        );

        // Another owner holds it.
        let another = WorkOwner::new(WorkOwnerKey::agent("another").expect("owner key"));
        scene.claim(another, None).await;
        assert_eq!(asked(&scene, TARGET, STATED).await, Verdict::ClaimLost);
        assert_eq!(
            scene.weighing().await.record,
            attention_dsl::AttentionWeighingRecord::Started,
            "the record stays started"
        );

        // A start made with no claim, and the target claims afterwards (the
        // first hand-over arrived and the turn took the item): nothing is
        // lost, and the weighing reads "started".
        let mut scene = Scene::new("started unclaimed, claimed by its turn").await;
        let now = Utc::now();
        scene.mark_at(now).await;
        assert_eq!(
            scene.decide_at(scene.item.revision, 0, now).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        assert_eq!(scene.weighing().await.started_claimed_at_utc_ms, 0);
        scene.claim(scene.target.clone(), None).await;
        assert_eq!(asked(&scene, TARGET, STATED).await, Verdict::HandOverAgain);
        assert_eq!(
            asked(&scene, TARGET, NOT_STATED).await,
            Verdict::DoNotResubmit
        );
        // Beside another owner's claim it is lost, bound or not.
        scene.release().await;
        let another = WorkOwner::new(WorkOwnerKey::agent("another").expect("owner key"));
        scene.claim(another, None).await;
        assert_eq!(asked(&scene, TARGET, STATED).await, Verdict::ClaimLost);
    }

    /// THE BIND ASKS CONTINUITY. A record is bound to the target's live
    /// claim for a start, inside a decision. The machine takes the bind
    /// only with its own answer that the host's witness carries the
    /// ledger: a reading that asked no witness binds nothing.
    #[tokio::test]
    async fn attention_claim_is_bound_only_on_a_carried_ledger() {
        let mut scene = Scene::new("bound only while carried").await;
        scene.claim(scene.target.clone(), None).await;
        let guard = scene.store.inner.read().await;
        let reading = guard
            .weighing_reading(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
                Utc::now(),
            )
            .expect("the reading");
        let asked_no_witness = reading.scene.clone();
        assert!(!asked_no_witness.continuity_carried);
        let refused = super::apply_weighing(
            &asked_no_witness.binding,
            asked_no_witness.weighing,
            super::bind_input(&asked_no_witness),
        );
        assert!(refused.is_err(), "bound on a ledger that is not carried");

        let carried = reading
            .scene
            .assuming_continuity()
            .expect("the machine's answer");
        assert!(carried.continuity_carried);
        let (bound, _) = super::apply_weighing(
            &carried.binding,
            carried.weighing,
            super::bind_input(&carried),
        )
        .expect("bound on a carried ledger");
        assert_ne!(bound.bound_claimed_at_utc_ms, 0);
    }

    /// A RECONCILIATION BEHIND THE BOUNDARY NEVER TAKES A STANDING START.
    /// The scope is the actor's and the machine guards it. Under the scope
    /// of the records behind a boundary a record started in the ledger's
    /// current epoch is refused and nothing is written; an unresolved
    /// record is taken. The named act takes the standing start. After a
    /// declared restore a started record is of another epoch, and is then
    /// behind the boundary.
    #[tokio::test]
    async fn attention_reconciliation_behind_the_boundary_refuses_a_standing_start() {
        fn behind(
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            starts: u64,
        ) -> AttentionReconciliation {
            AttentionReconciliation {
                scope: attention_dsl::AttentionReconciliationScope::RecordsBehindTheBoundary,
                ..reconciliation(binding, item, starts)
            }
        }

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a standing start and a record beside it").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let beside = scene.bind(&item, session_target()).await;
        let item = scene.item(&item).await;
        let rows = scene.ledger_rows();

        let refused = reconcile(&scene, &binding, &behind(&binding, &item, 1));
        assert!(
            matches!(
                refused,
                Err(AttentionLedgerError::Refused {
                    act: "the reconciliation",
                    ..
                })
            ),
            "{refused:?}"
        );
        assert_eq!(scene.ledger_rows(), rows, "a refusal writes nothing");
        assert!(receipts(&scene).is_empty());

        reconcile(&scene, &beside, &behind(&beside, &item, 0)).expect("the unresolved record");
        assert_eq!(
            record_of(&scene, &beside),
            Some(attention_dsl::AttentionWeighingRecord::Baselined)
        );
        reconcile(&scene, &binding, &reconciliation(&binding, &item, 1))
            .expect("the named act takes the standing start");

        let item = scene.start_a_turn(&binding, &item).await;
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        reconcile(&scene, &binding, &behind(&binding, &item, 2))
            .expect("a start of another epoch is behind the boundary");
        assert_eq!(
            record_of(&scene, &binding),
            Some(attention_dsl::AttentionWeighingRecord::Baselined)
        );
    }

    /// THE RECORDS THAT AWAIT A RECONCILIATION ARE THE ONES THE MACHINE
    /// WOULD TAKE. The read lists, for one namespace, every record the
    /// machine's own reconciliation arm accepts as a dry run under the
    /// scope that is asked, with what a reconciliation of it names, and
    /// writes nothing. Baselined records await nothing. A standing start is
    /// listed for the named act and not behind the boundary; an unresolved
    /// record is listed for both, and each entry reconciles as it is
    /// listed. A file with no ledger, a handle with no witness on an
    /// enrolled ledger and a ledger the witness does not carry are each
    /// refused typed before any record, and the read never unseats the
    /// witness. After the declared restore every record is of another
    /// epoch and is listed.
    #[tokio::test]
    async fn attention_records_awaiting_reconciliation_are_the_ones_the_machine_would_take() {
        use attention_dsl::AttentionReconciliationScope as Scope;
        fn awaiting(
            scene: &Durable,
            item: &WorkItem,
            scope: Scope,
        ) -> Result<Vec<super::AttentionRecordAwaiting>, AttentionLedgerError> {
            scene.store.attention_records_awaiting_reconciliation_at(
                &item.realm_id,
                &item.namespace,
                scope,
                Utc::now(),
            )
        }
        fn ids(records: &[super::AttentionRecordAwaiting]) -> Vec<String> {
            records
                .iter()
                .map(|record| record.binding_id.as_str().to_string())
                .collect()
        }
        fn sorted(bindings: &[&WorkAttentionBinding]) -> Vec<String> {
            let mut ids: Vec<String> = bindings
                .iter()
                .map(|binding| binding.binding_id.as_str().to_string())
                .collect();
            ids.sort();
            ids
        }

        let no_ledger = Durable::new(false);
        let (item, _) = no_ledger.goal("no ledger").await;
        let read = awaiting(&no_ledger, &item, Scope::NamedRecord);
        assert!(
            matches!(read, Err(AttentionLedgerError::NoLedger)),
            "{read:?}"
        );

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("started, with a record beside it").await;
        let (_, settled) = scene.goal("settled").await;
        assert!(
            awaiting(&scene, &item, Scope::NamedRecord)
                .expect("the read")
                .is_empty(),
            "baselined records await nothing"
        );
        let started_item = scene.start_a_turn(&binding, &item).await;
        let beside = scene.bind(&started_item, session_target()).await;
        let item = scene.item(&started_item).await;
        let rows = scene.ledger_rows();
        let counts = scene.witness.counts();

        let named = awaiting(&scene, &item, Scope::NamedRecord).expect("the read");
        assert_eq!(ids(&named), sorted(&[&binding, &beside]));
        let started = named
            .iter()
            .find(|record| record.binding_id == binding.binding_id)
            .expect("the standing start");
        assert_eq!(
            (
                started.record,
                started.starts,
                started.item_revision,
                started.binding_revision,
                started.record_epoch == started.ledger_epoch,
            ),
            (
                attention_dsl::AttentionWeighingRecord::Started,
                1,
                item.revision,
                binding.machine_state.revision,
                true,
            )
        );

        let behind = awaiting(&scene, &item, Scope::RecordsBehindTheBoundary).expect("the read");
        assert_eq!(
            ids(&behind),
            sorted(&[&beside]),
            "a standing start is named singly"
        );
        assert_eq!(
            (behind[0].record, behind[0].starts, behind[0].verdict),
            (
                attention_dsl::AttentionWeighingRecord::Unresolved,
                0,
                attention_dsl::AttentionWeighingVerdict::Unresolved,
            )
        );
        assert_eq!(scene.ledger_rows(), rows, "the read writes nothing");
        assert_eq!(scene.witness.counts(), counts);

        // Each entry reconciles as it is listed.
        for record in &behind {
            reconcile(
                &scene,
                &beside,
                &AttentionReconciliation {
                    expected_binding_revision: record.binding_revision,
                    fenced_item_revision: record.item_revision,
                    offered_starts: record.starts,
                    grant: attention_dsl::AttentionReconciliationGrant::HostOperator,
                    scope: Scope::RecordsBehindTheBoundary,
                    principal: "operator".to_string(),
                    reason: "listed behind the boundary".to_string(),
                    acknowledges_incomplete_end: false,
                },
            )
            .expect("the listed record");
        }
        assert!(
            awaiting(&scene, &item, Scope::RecordsBehindTheBoundary)
                .expect("the read")
                .is_empty()
        );

        // A handle that holds no witness, on the enrolled ledger.
        let elsewhere =
            SqliteWorkGraphStore::open(Durable::path(&scene.dir)).expect("open elsewhere");
        let read = elsewhere.attention_records_awaiting_reconciliation_at(
            &item.realm_id,
            &item.namespace,
            Scope::NamedRecord,
            Utc::now(),
        );
        assert!(
            matches!(read, Err(AttentionLedgerError::WitnessNotHeld)),
            "{read:?}"
        );
        drop(elsewhere);

        // The state is put back to before the turn's end: the witness does
        // not carry the ledger, nothing is listed, and the read settles and
        // unseats nothing.
        let aside = tempfile::tempdir().expect("a place aside");
        copy_store_files(&scene, aside.path());
        scene
            .complete(&binding, started_item.revision, 0)
            .expect("the completion");
        put_store_files_back(&scene, aside.path());
        let scene = scene.reopen();
        let read = awaiting(&scene, &item, Scope::RecordsBehindTheBoundary);
        assert!(
            matches!(read, Err(AttentionLedgerError::ContinuityNotCarried)),
            "{read:?}"
        );
        assert!(!scene.witness.unseated(), "the read unseats nothing");

        // The operator's order: the declared restore, then the list.
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        let everything = sorted(&[&binding, &beside, &settled]);
        assert_eq!(
            ids(&awaiting(&scene, &item, Scope::RecordsBehindTheBoundary).expect("the read")),
            everything,
            "every record of another epoch is behind the boundary"
        );
        assert_eq!(
            ids(&awaiting(&scene, &item, Scope::NamedRecord).expect("the read")),
            everything
        );
    }

    /// The memory store lists through the same machine: nothing while the
    /// record is baselined, the standing start for the named act and not
    /// behind the boundary, and a store with no ledger is refused.
    #[tokio::test]
    async fn attention_records_awaiting_reconciliation_in_the_memory_store_follow_the_same_machine()
    {
        use attention_dsl::AttentionReconciliationScope as Scope;
        let scene = Scene::new("awaiting in memory").await;
        let read = |scope| {
            scene.store.attention_records_awaiting_reconciliation(
                &scene.item.realm_id,
                &scene.item.namespace,
                scope,
            )
        };
        assert!(read(Scope::NamedRecord).await.expect("the read").is_empty());
        let now = Utc::now();
        scene.mark_at(now).await;
        assert_eq!(
            scene.decide_at(scene.item.revision, 0, now).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let named = read(Scope::NamedRecord).await.expect("the read");
        assert_eq!(named.len(), 1);
        assert_eq!(
            (
                named[0].binding_id.clone(),
                named[0].record,
                named[0].starts,
                named[0].item_revision,
            ),
            (
                scene.binding.binding_id.clone(),
                attention_dsl::AttentionWeighingRecord::Started,
                1,
                scene.item.revision,
            )
        );
        assert!(
            read(Scope::RecordsBehindTheBoundary)
                .await
                .expect("the read")
                .is_empty()
        );

        let no_ledger = MemoryWorkGraphStore::new();
        let read = no_ledger
            .attention_records_awaiting_reconciliation(
                &scene.item.realm_id,
                &scene.item.namespace,
                Scope::NamedRecord,
            )
            .await;
        assert!(
            matches!(read, Err(AttentionLedgerError::NoLedger)),
            "{read:?}"
        );
    }

    /// A COMPLETION TAKES NO WORD FROM ITS CALLER ON HOW FAR THE TURN WROTE.
    /// A turn writes its item twice through a path that carries nothing
    /// for the ledger. Whatever value the completion's caller passes
    /// (before the started revision, the started revision, the item's,
    /// past the item's) the completion is taken and leaves the same
    /// record: weighed at the started revision, since the store recorded
    /// no write of the turn. Those writes owe one turn, after a restart as
    /// well. A turn that wrote nothing weighs the revision it was started
    /// at; a later write, anybody's, owes a turn.
    #[tokio::test]
    async fn attention_completion_takes_no_word_from_its_caller() {
        let mut left = Vec::new();
        for value in ["before the start", "the start", "the item", "past the item"] {
            let scene = Durable::new(true);
            let (item, binding) = scene.goal("the turn writes its own item").await;
            let started = scene.start_a_turn(&binding, &item).await;
            let written = scene.move_item(&started).await;
            let written = scene.move_item(&written).await;
            assert_eq!(written.revision, started.revision + 2);
            let callers_value = match value {
                "before the start" => started.revision - 1,
                "the start" => started.revision,
                "the item" => written.revision,
                _ => written.revision + 1,
            };
            let weighed = scene.complete_through(&binding, started.revision, 0, callers_value);
            assert!(weighed.is_ok(), "{value}: {weighed:?}");
            let weighed = weighed.expect("the completion");
            assert_eq!(
                (
                    weighed.record,
                    weighed.weighed_item_revision,
                    weighed.starts
                ),
                (
                    attention_dsl::AttentionWeighingRecord::Weighed,
                    started.revision,
                    1
                ),
                "{value}: weighed at the started revision"
            );
            left.push(weighed);
            let scene = scene.reopen();
            assert_eq!(
                scene.decide(&binding, &written, 1),
                AttentionTurnStartDecision::Started { starts: 2 },
                "{value}: writes the store could not attribute owe a turn, after a restart too"
            );
        }
        assert!(
            left.iter().all(|weighed| *weighed == left[0]),
            "the caller's value changes nothing of the stored record: {left:?}"
        );

        // A turn that wrote nothing weighs the revision it was started at;
        // a later write, anybody's, owes a turn.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("the turn wrote nothing").await;
        let started = scene.start_a_turn(&binding, &item).await;
        let weighed = scene
            .complete(&binding, started.revision, 0)
            .expect("the completion");
        assert_eq!(weighed.weighed_item_revision, started.revision);
        assert_eq!(
            scene.decide(&binding, &started, 1),
            AttentionTurnStartDecision::UpToDate
        );
        let moved = scene.move_item(&started).await;
        assert_eq!(
            scene.decide(&binding, &moved, 1),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
    }

    /// The memory store completes through the same machine: a caller's
    /// value past the item is no refusal and no word, and the record is
    /// weighed at the started revision.
    #[tokio::test]
    async fn attention_completion_in_the_memory_store_takes_no_word_from_its_caller() {
        let scene = Scene::new("completed in memory").await;
        let now = Utc::now();
        scene.mark_at(now).await;
        let started = scene.item.revision;
        assert_eq!(
            scene.decide_at(started, 0, now).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let weighed = scene
            .complete_through(started, 0, started + 1)
            .await
            .expect("the completion");
        assert_eq!(
            (weighed.record, weighed.weighed_item_revision),
            (attention_dsl::AttentionWeighingRecord::Weighed, started)
        );
    }

    /// THE LEDGER'S READS REFUSE BEFORE ANY ROW, AND THE NAMESPACES ARE
    /// LISTED. The listing names every namespace that holds ledger rows
    /// with its count of rows, and writes nothing. On a ledger the witness
    /// does not carry, the listing and reading a namespace that holds
    /// no row at all are refused with the same typed answer as a namespace
    /// with rows: the machine is asked once for the ledger, not once per
    /// row. After the declared restore both answer, and a namespace with no
    /// row lists no record.
    #[tokio::test]
    async fn attention_ledger_reads_refuse_an_uncarried_ledger_before_any_row() {
        use attention_dsl::AttentionReconciliationScope as Scope;
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("one namespace with two rows").await;
        let empty = WorkNamespace::new("holds-no-row").expect("namespace");
        let started = scene.start_a_turn(&binding, &item).await;
        let _beside = scene.bind(&started, session_target()).await;
        let rows = scene.ledger_rows();

        let listed = scene
            .store
            .attention_ledger_namespaces()
            .expect("the listing");
        assert_eq!(
            listed,
            vec![super::AttentionLedgerNamespace {
                realm_id: item.realm_id.clone(),
                namespace: item.namespace.clone(),
                rows: 2,
                unreachable_rows: 0,
            }]
        );
        assert!(
            scene
                .store
                .attention_records_awaiting_reconciliation_at(
                    &item.realm_id,
                    &empty,
                    Scope::NamedRecord,
                    Utc::now(),
                )
                .expect("reading a namespace with no row")
                .is_empty()
        );
        assert_eq!(scene.ledger_rows(), rows, "the reads write nothing");

        // The state is put back to before the turn's end.
        let aside = tempfile::tempdir().expect("a place aside");
        copy_store_files(&scene, aside.path());
        scene
            .complete(&binding, started.revision, 0)
            .expect("the completion");
        put_store_files_back(&scene, aside.path());
        let scene = scene.reopen();
        let read = scene.store.attention_records_awaiting_reconciliation_at(
            &item.realm_id,
            &empty,
            Scope::NamedRecord,
            Utc::now(),
        );
        assert!(
            matches!(read, Err(AttentionLedgerError::ContinuityNotCarried)),
            "a namespace with no row: {read:?}"
        );
        let listed = scene.store.attention_ledger_namespaces();
        assert!(
            matches!(listed, Err(AttentionLedgerError::ContinuityNotCarried)),
            "{listed:?}"
        );
        assert!(!scene.witness.unseated(), "the reads unseat nothing");

        // A handle that holds no witness, on the enrolled ledger.
        let elsewhere =
            SqliteWorkGraphStore::open(Durable::path(&scene.dir)).expect("open elsewhere");
        let listed = elsewhere.attention_ledger_namespaces();
        assert!(
            matches!(listed, Err(AttentionLedgerError::WitnessNotHeld)),
            "{listed:?}"
        );
        drop(elsewhere);

        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        let listed = scene
            .store
            .attention_ledger_namespaces()
            .expect("the listing");
        assert_eq!(
            listed
                .iter()
                .map(|listed| (listed.namespace.clone(), listed.rows))
                .collect::<Vec<_>>(),
            vec![(item.namespace.clone(), 2)]
        );
        assert!(
            scene
                .store
                .attention_records_awaiting_reconciliation_at(
                    &item.realm_id,
                    &empty,
                    Scope::NamedRecord,
                    Utc::now(),
                )
                .expect("reading a namespace with no row")
                .is_empty()
        );
    }

    /// The memory store lists its namespaces through the same head, and a
    /// store with no ledger is refused.
    #[tokio::test]
    async fn attention_ledger_namespaces_in_the_memory_store() {
        let scene = Scene::new("listed in memory").await;
        assert_eq!(
            scene
                .store
                .attention_ledger_namespaces()
                .await
                .expect("the listing"),
            vec![super::AttentionLedgerNamespace {
                realm_id: scene.item.realm_id.clone(),
                namespace: scene.item.namespace.clone(),
                rows: 1,
                unreachable_rows: 0,
            }]
        );
        let no_ledger = MemoryWorkGraphStore::new();
        let listed = no_ledger.attention_ledger_namespaces().await;
        assert!(
            matches!(listed, Err(AttentionLedgerError::NoLedger)),
            "{listed:?}"
        );
    }

    /// A STORE THAT TAKES NO HOST START SAYS SO. The trait's default
    /// answers "not taken": a host is never told that a store which
    /// ignores the call took its opt-in or its witness. The answer that
    /// claims nothing is also the attempt verdict's default.
    #[tokio::test]
    async fn attention_ledger_host_start_default_takes_nothing() {
        use crate::WorkGraphStore;
        use crate::store::{AttentionLedgerHostStart, AttentionLedgerHostStartOutcome};
        let opted_in = AttentionLedgerHostStart {
            opted_in: true,
            witness_place: None,
        };
        let memory = MemoryWorkGraphStore::new();
        assert_eq!(
            memory
                .attention_ledger_host_start(&opted_in)
                .await
                .expect("the default"),
            AttentionLedgerHostStartOutcome::NotTaken
        );
        assert!(memory.attention_ledger_head().await.is_none());
        assert_eq!(
            attention_dsl::AttentionAttemptVerdict::default(),
            attention_dsl::AttentionAttemptVerdict::Closed
        );
    }

    /// The parts of a goal as the service builds them, for a creating act
    /// that says who made the binding.
    fn goal_parts(
        realm_id: &str,
        namespace: &WorkNamespace,
        title: &str,
        mode: WorkAttentionMode,
    ) -> (
        WorkItem,
        crate::types::WorkGraphEvent,
        WorkAttentionBinding,
        crate::types::WorkGraphEvent,
    ) {
        let now = Utc::now();
        let (item, item_event) = crate::machine::WorkGraphMachine::create_item(
            crate::types::CreateWorkItemRequest {
                realm_id: Some(realm_id.to_string()),
                namespace: Some(namespace.clone()),
                title: title.to_string(),
                description: None,
                completion_policy: WorkCompletionPolicy::SelfAttest,
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                finish_by: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            },
            realm_id.to_string(),
            namespace.clone(),
            now,
        )
        .expect("the item");
        let (attention, attention_event) = binding_parts(&item, mode);
        (item, item_event, attention, attention_event)
    }

    /// A new binding of `item` for a session of its own, with its event.
    fn binding_parts(
        item: &WorkItem,
        mode: WorkAttentionMode,
    ) -> (WorkAttentionBinding, crate::types::WorkGraphEvent) {
        let now = Utc::now();
        let attention = WorkAttentionBinding {
            binding_id: crate::WorkAttentionBindingId::generated(),
            work_ref: crate::types::WorkItemRef {
                realm_id: item.realm_id.clone(),
                namespace: item.namespace.clone(),
                item_id: item.id.clone(),
            },
            target: session_target().to_attention_target(),
            mode,
            status: crate::types::WorkAttentionStatus::Active,
            machine_state: Default::default(),
            delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
            projection_policy: AttentionProjectionPolicy::default(),
            created_at: now,
            updated_at: now,
        };
        let event = crate::types::WorkGraphEvent::graph(
            item.realm_id.clone(),
            item.namespace.clone(),
            crate::types::WorkGraphEventKind::AttentionCreated,
            now,
            serde_json::json!({ "attention": attention }),
        );
        (attention, event)
    }

    /// A BINDING MADE BY ANOTHER THAN ITS TARGET OWES ITS FIRST TURN. A
    /// host hands an idle member a goal: the binding pursues its item and
    /// somebody other than its target made it, so its first record is
    /// never weighed and the turn starts with no second write, once. A
    /// binding its own target makes, a creation that does not say who made
    /// it and a binding in another mode are baselined: nothing is owed
    /// until the item moves. The rule opens nothing: a replayed creation
    /// writes nothing, a binding beside a standing start and an adopted
    /// binding begin unresolved whoever makes them, a host that has not
    /// opted in starts nothing, and on a ledger that is not carried the
    /// owed record starts nothing and waits, after the declared restore,
    /// for its reconciliation.
    #[tokio::test]
    async fn attention_binding_made_by_another_than_its_target_owes_its_first_turn() {
        use crate::WorkGraphStore;
        use crate::store::AttentionBindingCreator as Creator;
        use attention_dsl::AttentionWeighingRecord as Record;
        async fn created(
            scene: &Durable,
            seed: &WorkItem,
            title: &str,
            mode: WorkAttentionMode,
            creator: Creator,
        ) -> (WorkItem, WorkAttentionBinding) {
            let (item, item_event, attention, attention_event) =
                goal_parts(&seed.realm_id, &seed.namespace, title, mode);
            scene
                .store
                .insert_goal_created_by(item, item_event, attention, attention_event, creator)
                .await
                .expect("the goal")
        }

        let scene = Durable::new(true);
        // Nothing says that another than its target made the scene's own
        // goal: baselined.
        let (seed, seeded) = scene.goal("made with no word on who made it").await;
        assert_eq!(record_of(&scene, &seeded), Some(Record::Baselined));

        // A host hands an idle member a goal.
        let (item, binding) = created(
            &scene,
            &seed,
            "handed to an idle member",
            WorkAttentionMode::Pursue,
            Creator::AnotherThanTheTarget,
        )
        .await;
        let first = scene.row(&binding).expect("the first row").weighing;
        assert_eq!(
            (
                first.record,
                first.weighed_item_revision,
                first.starts,
                first.bound_claimed_at_utc_ms,
            ),
            (Record::NeverWeighed, 0, 0, 0)
        );
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::Started { starts: 1 },
            "the creation owes the first turn, with no second write"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::AlreadyStarted
        );
        // A binding beside the standing start begins unresolved, whoever
        // makes it.
        let (beside, beside_event) = binding_parts(&item, WorkAttentionMode::Pursue);
        let current = scene.item(&item).await;
        let beside = scene
            .store
            .insert_attention_for_existing_item_created_by(
                beside,
                current.revision,
                beside_event,
                Creator::AnotherThanTheTarget,
            )
            .await
            .expect("the binding beside it");
        assert_eq!(record_of(&scene, &beside), Some(Record::Unresolved));
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion");
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate,
            "the creation started one turn"
        );

        // Nothing is owed by these creations.
        for (title, mode, creator) in [
            (
                "made by its own target",
                WorkAttentionMode::Pursue,
                Creator::Target,
            ),
            (
                "made by nobody who said",
                WorkAttentionMode::Pursue,
                Creator::NotStated,
            ),
            (
                "reviewed, not pursued",
                WorkAttentionMode::Review,
                Creator::AnotherThanTheTarget,
            ),
        ] {
            let (item, binding) = created(&scene, &seed, title, mode, creator).await;
            assert_eq!(
                record_of(&scene, &binding),
                Some(Record::Baselined),
                "{title}"
            );
            assert_eq!(
                scene.decide(&binding, &item, 0),
                AttentionTurnStartDecision::UpToDate,
                "{title}"
            );
        }

        // A replayed creation is refused and writes nothing: it owes
        // nothing new and starts nothing twice.
        let (item, item_event, attention, attention_event) = goal_parts(
            &seed.realm_id,
            &seed.namespace,
            "made once",
            WorkAttentionMode::Pursue,
        );
        let (made_item, made) = scene
            .store
            .insert_goal_created_by(
                item.clone(),
                item_event.clone(),
                attention.clone(),
                attention_event.clone(),
                Creator::AnotherThanTheTarget,
            )
            .await
            .expect("the goal");
        assert_eq!(
            scene.decide(&made, &made_item, 0),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let rows = scene.ledger_rows();
        let counts = head_counts(&scene);
        let replayed = scene
            .store
            .insert_goal_created_by(
                item,
                item_event,
                attention,
                attention_event,
                Creator::AnotherThanTheTarget,
            )
            .await;
        assert!(replayed.is_err(), "a replayed creation: {replayed:?}");
        assert_eq!(scene.ledger_rows(), rows, "the replay writes nothing");
        assert_eq!(head_counts(&scene), counts);
        assert_eq!(
            scene.decide(&made, &made_item, 1),
            AttentionTurnStartDecision::AlreadyStarted
        );

        // An adopted binding begins unresolved, whoever is said to have
        // made it.
        let (_, _, adopted, _) = goal_parts(
            &seed.realm_id,
            &seed.namespace,
            "older than the ledger",
            WorkAttentionMode::Pursue,
        );
        let adopted_first = super::mint_first_record_created_by(
            &adopted,
            1,
            attention_dsl::AttentionWeighingOrigin::EarlierStartUnresolved,
            Creator::AnotherThanTheTarget,
            None,
        )
        .expect("the adopted binding's first record");
        assert_eq!(adopted_first.weighing.record, Record::Unresolved);

        // A host that has not opted in starts nothing for the owed record.
        let (item, binding) = created(
            &scene,
            &seed,
            "handed over by a host that has not opted in",
            WorkAttentionMode::Pursue,
            Creator::AnotherThanTheTarget,
        )
        .await;
        let opted_out = scene
            .store
            .decide_attention_turn_start_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                AttentionTurnStartOffer {
                    expected_binding_revision: binding.machine_state.revision,
                    projected_item_revision: item.revision,
                    offered_starts: 0,
                    turn_starts_enabled: false,
                    handover_target: TARGET.to_string(),
                },
                Utc::now(),
            )
            .expect("the decision");
        assert_eq!(opted_out, AttentionTurnStartDecision::OptedOut);
        assert_eq!(record_of(&scene, &binding), Some(Record::NeverWeighed));

        // The state is put back: the ledger is not carried, the owed record
        // starts nothing, and after the declared restore it is of an older
        // epoch and waits for its reconciliation.
        let aside = tempfile::tempdir().expect("a place aside");
        copy_store_files(&scene, aside.path());
        scene
            .complete(&made, made_item.revision, 0)
            .expect("the completion");
        put_store_files_back(&scene, aside.path());
        let scene = scene.reopen();
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::Untrusted
        );
    }

    /// The memory store records the creator through the same machine.
    #[tokio::test]
    async fn attention_binding_made_by_another_in_the_memory_store_owes_its_first_turn() {
        use crate::WorkGraphStore;
        use crate::store::AttentionBindingCreator as Creator;
        let scene = Scene::new("the scene's own goal").await;
        let (item, item_event, attention, attention_event) = goal_parts(
            &scene.item.realm_id,
            &scene.item.namespace,
            "handed to an idle member in memory",
            WorkAttentionMode::Pursue,
        );
        let (item, binding) = scene
            .store
            .insert_goal_created_by(
                item,
                item_event,
                attention,
                attention_event,
                Creator::AnotherThanTheTarget,
            )
            .await
            .expect("the goal");
        assert_eq!(
            scene
                .store
                .attention_weighing(&item.realm_id, &item.namespace, &binding.binding_id)
                .await
                .map(|weighing| weighing.record),
            Some(attention_dsl::AttentionWeighingRecord::NeverWeighed)
        );
        let decision = scene
            .store
            .decide_attention_turn_start(
                &item.realm_id,
                &item.namespace,
                &binding.binding_id,
                AttentionTurnStartOffer {
                    expected_binding_revision: binding.machine_state.revision,
                    projected_item_revision: item.revision,
                    offered_starts: 0,
                    turn_starts_enabled: true,
                    handover_target: TARGET.to_string(),
                },
            )
            .await
            .expect("the decision");
        assert_eq!(decision, AttentionTurnStartDecision::Started { starts: 1 });
    }

    /// The durable store stays unwind safe with the continuity witness it
    /// holds, as it was before it held one: a host may keep the store
    /// across a caught panic.
    #[test]
    fn attention_durable_store_stays_unwind_safe() {
        fn unwind_safe<T: std::panic::UnwindSafe + std::panic::RefUnwindSafe>() {}
        unwind_safe::<crate::SqliteWorkGraphStore>();
    }

    /// A LATE END OF A REPLACED BINDING'S TURN. A completion that names the
    /// very start the replaced binding's record holds settles that start,
    /// also when the host restarted between the reassignment and the
    /// turn's end, and it settles nothing else: it is no new start, a
    /// second one is refused, and the replacement, created beside the open
    /// start, stays unresolved until it is reconciled, across one more
    /// restart too. On a ledger the witness does not carry, the same
    /// completion is refused and writes nothing.
    #[tokio::test]
    async fn attention_late_completion_of_a_replaced_start_settles_only_that_start() {
        use attention_dsl::AttentionWeighingRecord as Record;
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("replaced, restarted, then ended").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let (replaced, replacement) = scene.reassign(&binding, session_target()).await;
        assert_closed_unresolved(&scene, &replacement, &item);

        // The host restarts; the replaced binding's turn ends after it.
        let scene = scene.reopen();
        let started = scene.row(&replaced).expect("row");
        assert_eq!(started.weighing.record, Record::Started);
        let weighed = scene
            .complete(&replaced, item.revision, 0)
            .expect("the late completion of the replaced binding's turn");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: Record::Weighed,
                ..started.weighing
            },
            "the start is settled and no new one is counted"
        );
        assert_eq!(head_counts(&scene), (1, 1));
        let settled = scene.row(&replaced);
        assert!(
            scene
                .complete(&replaced, item.revision, 0)
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "the same completion a second time completes nothing"
        );
        assert_eq!(scene.row(&replaced), settled);
        assert_closed_unresolved(&scene, &replacement, &item);

        // One more restart: the old record is weighed, the replacement is
        // still unresolved.
        let scene = scene.reopen();
        assert_eq!(scene.row(&replaced), settled);
        assert_closed_unresolved(&scene, &replacement, &item);
        assert!(!scene.witness.unseated());

        // The fence. Another turn ends after the store was copied and the
        // copy is put back: the ledger is behind its witness. The late
        // completion of the replaced binding's turn is refused, nothing is
        // written, and the replacement stays as it was.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("replaced, then the state is put back").await;
        let (other_item, other) = scene.goal("ended after the copy").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let other_item = scene.start_a_turn(&other, &other_item).await;
        let (replaced, replacement) = scene.reassign(&binding, session_target()).await;
        let aside = tempfile::tempdir().expect("a place aside");
        copy_store_files(&scene, aside.path());
        scene
            .complete(&other, other_item.revision, 0)
            .expect("the completion");
        put_store_files_back(&scene, aside.path());
        let scene = scene.reopen();
        let rows = scene.ledger_rows();
        let late = scene.complete(&replaced, item.revision, 0);
        assert!(
            late.as_ref().is_err_and(machine_refused_through_the_store),
            "{late:?}"
        );
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");
        assert_eq!(head_counts(&scene), (2, 0));
        assert_eq!(
            scene.row(&replaced).expect("row").weighing.record,
            Record::Started
        );
        assert_eq!(
            scene.row(&replacement).map(|row| row.weighing),
            Some(unresolved())
        );
        assert_eq!(
            scene.decide(&replacement, &item, 0),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
    }

    /// A reassignment made at the store with who made the replacement said,
    /// as a service that knows hands it over: the replaced binding and its
    /// replacement, a binding in the same mode for a session of its own.
    /// `binding` is the stored binding as it stands.
    async fn reassign_made_by<S: crate::store::WorkGraphStore + ?Sized>(
        store: &S,
        item: &WorkItem,
        binding: &WorkAttentionBinding,
        creator: crate::store::AttentionBindingCreator,
    ) -> (WorkAttentionBinding, WorkAttentionBinding) {
        let now = Utc::now();
        let (replacement, replacement_event) = binding_parts(item, binding.mode);
        let expected_revision = binding.machine_state.revision;
        let previous = crate::machine::WorkAttentionMachine::supersede(
            binding.clone(),
            expected_revision,
            &replacement.binding_id,
            now,
        )
        .expect("the replaced binding is superseded");
        let previous_event = crate::types::WorkGraphEvent::graph(
            previous.work_ref.realm_id.clone(),
            previous.work_ref.namespace.clone(),
            crate::types::WorkGraphEventKind::AttentionUpdated,
            now,
            serde_json::json!({ "attention": previous }),
        );
        store
            .reassign_attention_cas_created_by(
                previous,
                expected_revision,
                previous_event,
                replacement,
                replacement_event,
                creator,
            )
            .await
            .expect("the reassignment")
    }

    /// A REPLACEMENT OVER OWED WORK BEGINS BY WHO MADE IT. A binding is
    /// replaced while a turn is owed to it and not started: it was marked,
    /// or its item moved past the revision it stood at. Made by another
    /// than its target, the pursuing replacement owes its first turn as any
    /// such creation does, and the turn starts once. Made by its own
    /// target, it is baselined: the target acts in its own turn on the item
    /// as it stands and owes itself no further start. Made by an act that
    /// does not say who made it, it begins unresolved: what cannot be
    /// authenticated neither starts the work nor clears it, and only a
    /// reconciliation opens the record. The replaced row stays as it was
    /// and starts nothing. Over a binding that stood at the item's revision
    /// nothing was owed, and a replacement not made by another is baselined.
    #[tokio::test]
    async fn attention_replacement_over_owed_work_begins_by_who_made_it() {
        use crate::store::AttentionBindingCreator as Creator;
        use attention_dsl::AttentionWeighingRecord as Record;
        let scene = Durable::new(true);
        let store = scene.store.as_ref();

        for marked in [true, false] {
            // Made by another than its target: owed, started once.
            let (item, first) = scene.goal("owed, replaced by another").await;
            let item = scene.move_item(&item).await;
            if marked {
                scene.mark(&first).expect("mark");
            }
            let owed = scene.row(&first);
            let (replaced, second) =
                reassign_made_by(store, &item, &first, Creator::AnotherThanTheTarget).await;
            assert_eq!(
                scene.row(&replaced),
                owed,
                "the replaced row stays as it was"
            );
            assert_eq!(record_of(&scene, &second), Some(Record::NeverWeighed));
            assert_eq!(
                scene.decide(&second, &item, 0),
                AttentionTurnStartDecision::Started { starts: 1 }
            );
            scene
                .complete(&second, item.revision, 0)
                .expect("the completion");
            assert_eq!(
                scene.decide(&second, &item, 1),
                AttentionTurnStartDecision::UpToDate,
                "it is owed once"
            );

            // Made by its own target: baselined at the item as it stands.
            let (item, first) = scene.goal("owed, taken over by its new target").await;
            let item = scene.move_item(&item).await;
            if marked {
                scene.mark(&first).expect("mark");
            }
            let (_, second) = reassign_made_by(store, &item, &first, Creator::Target).await;
            assert_eq!(
                scene.row(&second).map(|row| row.weighing),
                Some(baselined_at(item.revision))
            );
            assert_eq!(
                scene.decide(&second, &item, 0),
                AttentionTurnStartDecision::UpToDate,
                "a target that takes a binding over owes itself no start"
            );

            // Made by an act that does not say who made it: unresolved,
            // opened only by a reconciliation.
            let (item, first) = scene.goal("owed, replaced with no word on who did").await;
            let item = scene.move_item(&item).await;
            if marked {
                scene.mark(&first).expect("mark");
            }
            let owed = scene.row(&first);
            let (replaced, second) =
                reassign_made_by(store, &item, &first, Creator::NotStated).await;
            assert_eq!(
                scene.row(&replaced),
                owed,
                "the replaced row stays as it was"
            );
            assert_closed_unresolved(&scene, &second, &item);
            reconcile(&scene, &second, &reconciliation(&second, &item, 0))
                .expect("the reconciliation opens the record");
            assert_eq!(
                scene.row(&second).map(|row| row.weighing),
                Some(baselined_at(item.revision))
            );
        }

        // A binding at the item's revision was owed nothing.
        for creator in [Creator::Target, Creator::NotStated] {
            let (item, first) = scene.goal("weighed, then replaced").await;
            let (_, second) = reassign_made_by(store, &item, &first, creator).await;
            assert_eq!(
                scene.row(&second).map(|row| row.weighing),
                Some(baselined_at(item.revision)),
                "{creator:?}"
            );
            assert_eq!(
                scene.decide(&second, &item, 0),
                AttentionTurnStartDecision::UpToDate
            );
        }
        assert_eq!(head_counts(&scene), (2, 4));
    }

    /// TWO REPLACEMENTS IN A ROW. A binding that stands behind its item is
    /// replaced by another than its target, and that replacement is
    /// replaced the same way before any turn started: one turn starts, on
    /// the last binding, and the replaced rows count no start. An
    /// unresolved replacement is not opened by replacing it: its
    /// replacement begins unresolved whoever makes it.
    #[tokio::test]
    async fn attention_owed_turn_through_two_replacements_starts_once_and_unresolved_stays() {
        use crate::store::AttentionBindingCreator as Creator;
        use attention_dsl::AttentionWeighingRecord as Record;
        let scene = Durable::new(true);
        let store = scene.store.as_ref();
        let (item, first) = scene.goal("owed, replaced twice").await;
        let item = scene.move_item(&item).await;
        let (first, second) =
            reassign_made_by(store, &item, &first, Creator::AnotherThanTheTarget).await;
        let (second, third) =
            reassign_made_by(store, &item, &second, Creator::AnotherThanTheTarget).await;
        assert_eq!(record_of(&scene, &first), Some(Record::Baselined));
        assert_eq!(record_of(&scene, &second), Some(Record::NeverWeighed));
        assert_eq!(record_of(&scene, &third), Some(Record::NeverWeighed));
        assert_eq!(head_counts(&scene), (0, 0));

        assert_eq!(
            scene.decide(&third, &item, 0),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        assert_eq!(
            scene.decide(&third, &item, 1),
            AttentionTurnStartDecision::AlreadyStarted
        );
        scene
            .complete(&third, item.revision, 0)
            .expect("the completion");
        assert_eq!(
            scene.decide(&third, &item, 1),
            AttentionTurnStartDecision::UpToDate
        );
        assert_eq!(head_counts(&scene), (1, 1), "one start in the whole ledger");
        assert_eq!(record_of(&scene, &first), Some(Record::Baselined));
        assert_eq!(
            scene.row(&second).map(|row| row.weighing),
            Some(AttentionWeighing {
                record: Record::NeverWeighed,
                ..Default::default()
            }),
            "the replaced row in between counts no start"
        );

        // Unresolved passes on.
        let (item, first) = scene.goal("owed, replaced with no word, then again").await;
        let item = scene.move_item(&item).await;
        let (_, second) = reassign_made_by(store, &item, &first, Creator::NotStated).await;
        assert_closed_unresolved(&scene, &second, &item);
        for creator in [Creator::AnotherThanTheTarget, Creator::Target] {
            let (item, first) = scene
                .goal("owed, replaced with no word, then by a known maker")
                .await;
            let item = scene.move_item(&item).await;
            let (_, second) = reassign_made_by(store, &item, &first, Creator::NotStated).await;
            let (_, third) = reassign_made_by(store, &item, &second, creator).await;
            assert_closed_unresolved(&scene, &third, &item);
        }
    }

    /// AN OWED FIRST TURN WAITS FOR THE ITEM'S CLAIM. The binding is
    /// replaced by another than its target, to another target, while the
    /// previous target still holds the item's claim: the turn is owed to
    /// the replacement, it is not started while another owner's claim
    /// stands, nothing is written by the refused decision, and it starts
    /// once after the claim is released.
    #[tokio::test]
    async fn attention_owed_first_turn_waits_while_the_previous_target_holds_the_claim() {
        use crate::store::AttentionBindingCreator as Creator;
        use attention_dsl::AttentionWeighingRecord as Record;
        let scene = Durable::new(true);
        let (item, first) = scene
            .goal("owed while its first target holds the claim")
            .await;
        let item = scene.move_item(&item).await;
        let holder = WorkOwner::new(first.target.owner_key().expect("target key"));
        let item = scene.claim(&item, holder).await;
        let (_, second) = reassign_made_by(
            scene.store.as_ref(),
            &item,
            &first,
            Creator::AnotherThanTheTarget,
        )
        .await;
        let item = scene.item(&item).await;
        assert!(
            item.claim.is_some(),
            "the previous target's claim stands across the reassignment"
        );
        assert_eq!(record_of(&scene, &second), Some(Record::NeverWeighed));
        let owed = scene.row(&second);

        assert_eq!(
            scene.decide(&second, &item, 0),
            AttentionTurnStartDecision::ClaimLost,
            "no start beside another owner's claim"
        );
        assert_eq!(scene.row(&second), owed, "nothing was written");
        assert_eq!(head_counts(&scene), (0, 0));

        let item = scene.release(&item).await;
        assert_eq!(
            scene.decide(&second, &item, 0),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        assert_eq!(
            scene.decide(&second, &item, 1),
            AttentionTurnStartDecision::AlreadyStarted
        );
        assert_eq!(head_counts(&scene), (1, 0));
    }

    /// THE FIRST RECORD BY CREATOR, MODE AND WHAT WAS REPLACED, as the
    /// machine answers it with nothing unresolved before the binding. A
    /// pursuing binding made by another than its target is never weighed,
    /// whatever was replaced. A binding whose maker is not stated, in any
    /// mode, is unresolved over a replaced record that was owed a turn
    /// nobody started. Every other first record is baselined: a binding
    /// its own target made, a binding in another mode made by another, and
    /// one whose maker is not stated over nothing owed. With an earlier
    /// start unresolved, every first record is unresolved. Through the store,
    /// a reviewing binding behind its item that a host replaces is
    /// baselined.
    #[tokio::test]
    async fn attention_first_record_by_creator_mode_and_what_was_replaced() {
        use crate::store::AttentionBindingCreator as Creator;
        use attention_dsl::AttentionWeighingOrigin as Origin;
        use attention_dsl::AttentionWeighingRecord as Record;
        let scene = Durable::new(true);
        let (_, pursuing) = scene.goal("a pursuing replacement").await;
        let (reviewed, reviewing) = scene
            .goal_for(
                "a reviewing replacement",
                WorkAttentionMode::Review,
                session_target(),
            )
            .await;
        let at = 5;
        let replaced = |record, weighed_item_revision| {
            Some(AttentionWeighing {
                record,
                weighed_item_revision,
                ..Default::default()
            })
        };
        let first = |binding: &WorkAttentionBinding, creator, replaced| {
            super::mint_first_record_created_by(
                binding,
                at,
                Origin::BindingCreated,
                creator,
                replaced,
            )
            .expect("a first record")
            .weighing
            .record
        };
        let owed = [
            replaced(Record::NeverWeighed, 0),
            replaced(Record::Baselined, at - 1),
            replaced(Record::Weighed, at - 1),
        ];
        let owed_nothing = [
            None,
            replaced(Record::NoRecord, 0),
            replaced(Record::Baselined, at),
            replaced(Record::Weighed, at),
        ];
        for binding in [&pursuing, &reviewing] {
            let pursues = binding.mode == WorkAttentionMode::Pursue;
            for over in owed.into_iter().chain(owed_nothing) {
                assert_eq!(
                    first(binding, Creator::AnotherThanTheTarget, over),
                    if pursues {
                        Record::NeverWeighed
                    } else {
                        Record::Baselined
                    },
                    "another than the target, {:?}, over {over:?}",
                    binding.mode
                );
                assert_eq!(
                    first(binding, Creator::Target, over),
                    Record::Baselined,
                    "its own target, {:?}, over {over:?}",
                    binding.mode
                );
            }
            for over in owed {
                assert_eq!(
                    first(binding, Creator::NotStated, over),
                    Record::Unresolved,
                    "not stated, {:?}, over {over:?}",
                    binding.mode
                );
            }
            for over in owed_nothing {
                assert_eq!(
                    first(binding, Creator::NotStated, over),
                    Record::Baselined,
                    "not stated, {:?}, over {over:?}",
                    binding.mode
                );
            }
        }

        // An earlier start is unresolved: whoever made the binding, in
        // either mode and over whatever was replaced, it begins unresolved.
        for binding in [&pursuing, &reviewing] {
            for creator in [
                Creator::NotStated,
                Creator::Target,
                Creator::AnotherThanTheTarget,
            ] {
                for over in owed.into_iter().chain(owed_nothing) {
                    let record = super::mint_first_record_created_by(
                        binding,
                        at,
                        Origin::EarlierStartUnresolved,
                        creator,
                        over,
                    )
                    .expect("a first record")
                    .weighing
                    .record;
                    assert_eq!(
                        record,
                        Record::Unresolved,
                        "{creator:?}, {:?}, over {over:?}",
                        binding.mode
                    );
                }
            }
        }

        // Through the store: a host replaces a reviewing binding that
        // stands behind its item.
        let reviewed = scene.move_item(&reviewed).await;
        let (replaced_binding, replacement) = reassign_made_by(
            scene.store.as_ref(),
            &reviewed,
            &reviewing,
            Creator::AnotherThanTheTarget,
        )
        .await;
        assert_eq!(replacement.mode, WorkAttentionMode::Review);
        assert_eq!(
            record_of(&scene, &replaced_binding),
            Some(Record::Baselined)
        );
        assert_eq!(
            scene.row(&replacement).map(|row| row.weighing),
            Some(baselined_at(reviewed.revision))
        );
    }

    /// NOT SETTLED YET IS NOT CLOSED. A resolution is announced to the
    /// witness and committed by the ledger, and the witness has not
    /// counted it yet: the call after the commit was lost. The read that
    /// settles nothing answers that as its own typed refusal, for the
    /// listing and for a namespace's records, in both stores: not "not
    /// carried", which is closed until a declared restore. The reads
    /// write nothing, settle nothing and unseat nothing. The next act that
    /// settles counts the resolution, and the reads answer again.
    #[tokio::test]
    async fn attention_read_between_an_announcement_and_its_count_says_not_settled_yet() {
        use attention_dsl::AttentionReconciliationScope as Scope;
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended, not yet counted").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene.witness.refuse_next("resolutions_committed");
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion stands");
        assert_eq!(scene.witness.counts(), (1, 0));
        assert_eq!(head_counts(&scene), (1, 1));
        let rows = scene.ledger_rows();

        let listed = scene.store.attention_ledger_namespaces();
        assert!(
            matches!(listed, Err(AttentionLedgerError::AnnouncementOutstanding)),
            "{listed:?}"
        );
        let read = scene.store.attention_records_awaiting_reconciliation_at(
            &item.realm_id,
            &item.namespace,
            Scope::NamedRecord,
            Utc::now(),
        );
        assert!(
            matches!(read, Err(AttentionLedgerError::AnnouncementOutstanding)),
            "{read:?}"
        );
        assert_eq!(scene.ledger_rows(), rows, "the reads write nothing");
        assert_eq!(scene.witness.counts(), (1, 0), "the read settles nothing");
        assert!(!scene.witness.unseated());

        // A decision reads the witness inside its own write transaction:
        // that reading counts the resolution.
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::UpToDate
        );
        assert_eq!(scene.witness.counts(), (1, 1));
        scene
            .store
            .attention_ledger_namespaces()
            .expect("the listing answers again");
        assert!(
            scene
                .store
                .attention_records_awaiting_reconciliation_at(
                    &item.realm_id,
                    &item.namespace,
                    Scope::NamedRecord,
                    Utc::now(),
                )
                .expect("the read answers again")
                .is_empty()
        );

        // The memory store.
        let scene = Scene::new("ended in memory, not yet counted").await;
        let revision = scene.item.revision;
        assert_eq!(
            scene.decide_at(revision, 0, Utc::now()).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        scene.witness.refuse_next("resolutions_committed");
        scene
            .complete(revision, 0)
            .await
            .expect("the completion stands");
        let listed = scene.store.attention_ledger_namespaces().await;
        assert!(
            matches!(listed, Err(AttentionLedgerError::AnnouncementOutstanding)),
            "{listed:?}"
        );
        let read = scene
            .store
            .attention_records_awaiting_reconciliation(
                &scene.item.realm_id,
                &scene.item.namespace,
                Scope::NamedRecord,
            )
            .await;
        assert!(
            matches!(read, Err(AttentionLedgerError::AnnouncementOutstanding)),
            "{read:?}"
        );
        assert!(!scene.witness.unseated());
    }

    /// A LEDGER AND A WITNESS THAT COUNT DIFFERENT STARTS. After a pending
    /// start is settled, the witness names the ledger only when both count
    /// the same starts. A witness seated on fewer starts than the ledger
    /// holds, with no pending start that explains them, unseats itself at
    /// the next settling reading and nothing starts; so does one seated on
    /// more.
    #[tokio::test]
    async fn attention_witness_that_counts_other_starts_than_the_ledger_unseats() {
        for witness_starts in [0, 2] {
            let scene = Durable::new(true);
            let (item, binding) = scene.goal("one start in the ledger").await;
            let item = scene.start_a_turn(&binding, &item).await;
            scene
                .complete(&binding, item.revision, 0)
                .expect("the completion");
            assert_eq!(head_counts(&scene), (1, 1));
            let head = scene.store.attention_ledger_head().expect("the head");
            scene.witness.seat_on(&AttentionLedgerHeadFacts {
                committed_starts: witness_starts,
                ..head
            });
            assert!(!scene.witness.unseated());

            let item = scene.move_item(&item).await;
            let rows = scene.ledger_rows();
            assert_eq!(
                scene.decide(&binding, &item, 1),
                AttentionTurnStartDecision::ContinuityNotCarried,
                "a witness at {witness_starts} starts"
            );
            assert!(
                scene.witness.unseated(),
                "a witness at {witness_starts} starts"
            );
            assert_eq!(scene.ledger_rows(), rows, "nothing is written");
            assert_eq!(head_counts(&scene), (1, 1));
        }
    }

    /// AN OUTSTANDING ANNOUNCEMENT OF ANOTHER EPOCH IS NOT "NOT SETTLED
    /// YET". The witness says an announcement is outstanding only for the
    /// ledger it is seated on, at that ledger's epoch: there the next
    /// settling act counts the resolution or unseats the witness. A
    /// declared restore that raised the ledger's epoch and was cut before
    /// the witness was seated again leaves a witness of the older epoch;
    /// no settling reading settles its announcement, so the read answers
    /// "not carried", which is the truth until the witness is seated
    /// again.
    #[tokio::test]
    async fn attention_announcement_outstanding_in_another_epoch_reads_not_carried() {
        use attention_dsl::AttentionReconciliationScope as Scope;
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended, not counted, then a cut restore").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene.witness.refuse_next("resolutions_committed");
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion stands");
        let read = || {
            scene.store.attention_records_awaiting_reconciliation_at(
                &item.realm_id,
                &item.namespace,
                Scope::NamedRecord,
                Utc::now(),
            )
        };
        let same_epoch = read();
        assert!(
            matches!(
                same_epoch,
                Err(AttentionLedgerError::AnnouncementOutstanding)
            ),
            "{same_epoch:?}"
        );

        scene.witness.refuse_next("reseat");
        let cut = scene.store.declare_attention_weighing_restored();
        assert!(
            matches!(cut, Err(AttentionLedgerError::ContinuityWitness { .. })),
            "{cut:?}"
        );
        assert_eq!(
            scene.store.attention_ledger_head().expect("the head").epoch,
            2
        );
        assert_eq!(scene.witness.epoch(), Some(1));
        assert_eq!(
            scene.witness.counts(),
            (1, 0),
            "the announcement is still not counted"
        );
        let another_epoch = read();
        assert!(
            matches!(
                another_epoch,
                Err(AttentionLedgerError::ContinuityNotCarried)
            ),
            "{another_epoch:?}"
        );
    }

    /// A HOST'S START SETTLES THE WITNESS WHERE NO ACT WOULD. A process is
    /// killed between a resolution's commit and the witness's count, and
    /// nobody decides a binding of the store afterwards: no decision,
    /// attempt ask or resolution comes, so nothing settles the witness and
    /// the reads answer "not settled yet" each time they are asked. The
    /// settling reading a host makes once at its start counts the
    /// resolution and writes nothing to the ledger, and the reads answer.
    /// On a state that was put back it unseats the witness and answers
    /// that the ledger is not carried, as every settling act does. The
    /// memory store has the same entry.
    #[tokio::test]
    async fn attention_host_start_settling_reading_ends_not_settled_yet() {
        use attention_dsl::AttentionReconciliationScope as Scope;
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended, then the process died").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene.witness.refuse_next("resolutions_committed");
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion stands");
        let scene = scene.reopen();
        let rows = scene.ledger_rows();
        for asked in 0..2 {
            let refused = scene.store.attention_records_awaiting_reconciliation_at(
                &item.realm_id,
                &item.namespace,
                Scope::NamedRecord,
                Utc::now(),
            );
            assert!(
                matches!(refused, Err(AttentionLedgerError::AnnouncementOutstanding)),
                "asked {asked}: {refused:?}"
            );
        }
        assert_eq!(scene.witness.counts(), (1, 0));

        assert!(
            scene
                .store
                .settle_attention_continuity()
                .expect("the settling reading"),
            "the witness carries the ledger"
        );
        assert_eq!(scene.witness.counts(), (1, 1));
        assert!(!scene.witness.unseated());
        assert_eq!(
            scene.ledger_rows(),
            rows,
            "nothing is written to the ledger"
        );
        assert_eq!(head_counts(&scene), (1, 1));
        assert!(
            scene
                .store
                .attention_records_awaiting_reconciliation_at(
                    &item.realm_id,
                    &item.namespace,
                    Scope::NamedRecord,
                    Utc::now(),
                )
                .expect("the read answers")
                .is_empty()
        );

        // A state put back to before the turn's end.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("ended, then put back").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let aside = tempfile::tempdir().expect("a place aside");
        copy_store_files(&scene, aside.path());
        scene
            .complete(&binding, item.revision, 0)
            .expect("the completion");
        put_store_files_back(&scene, aside.path());
        let scene = scene.reopen();
        assert!(
            !scene
                .store
                .settle_attention_continuity()
                .expect("the settling reading"),
            "a ledger that was put back is not carried"
        );
        assert!(scene.witness.unseated());

        // The memory store.
        let scene = Scene::new("ended in memory, settled at a start").await;
        let revision = scene.item.revision;
        assert_eq!(
            scene.decide_at(revision, 0, Utc::now()).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        scene.witness.refuse_next("resolutions_committed");
        scene
            .complete(revision, 0)
            .await
            .expect("the completion stands");
        let refused = scene.store.attention_ledger_namespaces().await;
        assert!(
            matches!(refused, Err(AttentionLedgerError::AnnouncementOutstanding)),
            "{refused:?}"
        );
        assert!(
            scene
                .store
                .settle_attention_continuity()
                .await
                .expect("the settling reading")
        );
        scene
            .store
            .attention_ledger_namespaces()
            .await
            .expect("the listing answers");
    }

    /// A HOST THAT OPTED IN GETS A LEDGER A WITNESS IS ENROLLED FOR, OR A
    /// TYPED REFUSAL. The first creation for such a host is committed only
    /// with the witness enrolled. When the witness refuses the enrollment,
    /// no ledger is created and the refusal carries the reason: a refused
    /// start leaves no closed ledger behind, the next start meets the same
    /// refusal, and once the witness takes the enrollment the ledger is
    /// created. An existing ledger a witness is enrolled for is found. A
    /// handle that holds no witness is refused before anything is read or
    /// written, beside no ledger, beside a closed one and beside an
    /// enrolled one. A ledger that exists with no witness enrolled is
    /// refused as closed, and a ledger of a version this binary does not
    /// know as that.
    #[tokio::test]
    async fn attention_ledger_for_an_opted_in_host_is_enrolled_or_refused_typed() {
        let scene = Durable::new(false);
        for start in 0..2 {
            scene.witness.refuse_next("enroll");
            let refused = scene.store.ensure_attention_weighing_ledger_enrolled();
            assert!(
                matches!(
                    &refused,
                    Err(AttentionLedgerNotEnrolled::WitnessRefused { reason })
                        if reason == "the row made enroll fail"
                ),
                "start {start}: {refused:?}"
            );
            let head = scene.store.attention_ledger_head();
            assert!(
                matches!(head, Err(AttentionLedgerError::NoLedger)),
                "start {start}: no ledger was created: {head:?}"
            );
        }
        let created = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(created, Ok(AttentionEnrolledLedger::Created)),
            "{created:?}"
        );
        assert!(
            scene
                .store
                .attention_ledger_head()
                .expect("the head")
                .enrolled
        );
        let found = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(found, Ok(AttentionEnrolledLedger::Existed)),
            "{found:?}"
        );

        // A handle with no witness beside that enrolled ledger.
        let unheld = SqliteWorkGraphStore::open(Durable::path(&scene.dir)).expect("open");
        let refused = unheld.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(refused, Err(AttentionLedgerNotEnrolled::NoWitnessHeld)),
            "beside an enrolled ledger: {refused:?}"
        );

        // A handle with no witness on a file with no ledger: nothing at
        // all is written, and the plain creation then makes it closed.
        let dir = tempfile::tempdir().expect("temporary directory");
        let bare = SqliteWorkGraphStore::open(Durable::path(&dir)).expect("open");
        let refused = bare.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(refused, Err(AttentionLedgerNotEnrolled::NoWitnessHeld)),
            "beside no ledger: {refused:?}"
        );
        let head = bare.attention_ledger_head();
        assert!(
            matches!(head, Err(AttentionLedgerError::NoLedger)),
            "no ledger was created: {head:?}"
        );
        assert_eq!(
            bare.ensure_attention_weighing_ledger()
                .expect("the plain creation"),
            AttentionLedgerCreation::CreatedClosed {
                witness_refusal: None
            }
        );
        let refused = bare.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(refused, Err(AttentionLedgerNotEnrolled::NoWitnessHeld)),
            "beside a closed ledger: {refused:?}"
        );
        drop(bare);

        // A handle that holds a witness, beside that closed ledger.
        let held = Durable::over(dir, Arc::new(KeptWitness::default()));
        let closed = held.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(closed, Err(AttentionLedgerNotEnrolled::ExistsClosed)),
            "{closed:?}"
        );

        // A ledger of a later version.
        let scene = Durable::new(true);
        let (_, binding) = scene.goal("beside a later ledger").await;
        let rows = scene.ledger_rows();
        scene
            .raw()
            .execute(
                "UPDATE meerkat_schema SET version = 3
                  WHERE domain = 'workgraph-attention-weighing'",
                [],
            )
            .expect("a later ledger version");
        let scene = scene.reopen();
        let later = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(
                later,
                Err(AttentionLedgerNotEnrolled::UnknownVersion { version: 3 })
            ),
            "{later:?}"
        );
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");
        assert!(matches!(
            scene.mark(&binding),
            Err(AttentionLedgerError::UnknownLedgerVersion { version: 3 })
        ));
    }

    /// A LEDGER THAT IS CLOSED IS NEVER ANSWERED AS FINE. A file that holds
    /// rows of an earlier ledger whose head was lost gets its closed head
    /// at the first start of a host that opted in, and that start is
    /// refused with that reason; the next start finds the ledger and is
    /// refused because it exists closed. Beside such a ledger a read of its
    /// records answers the typed "not carried" with no act made, at the
    /// first start and at the next, so the state is never only a line in a
    /// log. The settling reading agrees both times: the witness does not
    /// carry it, and nothing starts until a declared restore.
    #[tokio::test]
    async fn attention_ledger_that_is_closed_is_refused_typed_at_each_start() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its head lost").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene
            .raw()
            .execute("DELETE FROM workgraph_attention_weighing_head", [])
            .expect("the head removed");

        // The first start.
        let scene = scene.reopen();
        let first = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(
                first,
                Err(AttentionLedgerNotEnrolled::CreatedClosedOverEarlierRows)
            ),
            "{first:?}"
        );
        let head = scene.store.attention_ledger_head().expect("the head");
        assert_eq!((head.epoch, head.enrolled), (2, false));
        // A read beside the closed ledger, before any act.
        let read = scene.store.attention_records_awaiting_reconciliation_at(
            &item.realm_id,
            &item.namespace,
            attention_dsl::AttentionReconciliationScope::NamedRecord,
            Utc::now(),
        );
        assert!(
            matches!(read, Err(AttentionLedgerError::ContinuityNotCarried)),
            "beside the ledger created closed: {read:?}"
        );
        assert!(
            !scene
                .store
                .settle_attention_continuity()
                .expect("the settling reading"),
            "a ledger created closed is not carried"
        );

        // The next start.
        let scene = scene.reopen();
        let second = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(second, Err(AttentionLedgerNotEnrolled::ExistsClosed)),
            "{second:?}"
        );
        let read = scene.store.attention_records_awaiting_reconciliation_at(
            &item.realm_id,
            &item.namespace,
            attention_dsl::AttentionReconciliationScope::NamedRecord,
            Utc::now(),
        );
        assert!(
            matches!(read, Err(AttentionLedgerError::ContinuityNotCarried)),
            "beside the existing closed ledger: {read:?}"
        );
        assert!(
            !scene
                .store
                .settle_attention_continuity()
                .expect("the settling reading"),
            "an existing closed ledger is not carried"
        );
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
    }

    /// A START THE SETTLING LEFT. The witness holds a pending start, the
    /// binding's row holds that start, and the ledger's count of starts is
    /// level with the witness's: the settling can roll the start neither
    /// forward (the ledger does not count it) nor back (the row holds it).
    /// A witness names the ledger only when both counts are level and no
    /// start is pending, so it unseats itself and keeps the start as the
    /// evidence; nothing is decided on that ledger and nothing is written.
    /// The same holds when the binding's row holds more than the pending
    /// start's count: a start is rolled back only when the binding has no
    /// row or a row below that count.
    #[tokio::test]
    async fn attention_witness_with_a_start_it_cannot_settle_unseats_at_level_counts() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a start nobody can settle").await;
        let item = scene.move_item(&item).await;
        scene.witness.refuse_next("start_committed");
        let refused = try_decide(&scene, &binding, &item, 0);
        assert!(
            matches!(refused, Err(AttentionLedgerError::ContinuityWitness { .. })),
            "{refused:?}"
        );
        assert_eq!(head_counts(&scene), (1, 0));
        assert_eq!(scene.witness.counts(), (0, 0));
        assert!(scene.witness.pending().is_some());

        // The ledger's count of starts is put level with the witness's
        // while the binding's row keeps the start.
        scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing_head SET committed_starts = 0 WHERE id = 1",
                [],
            )
            .expect("the count lowered");
        let scene = scene.reopen();
        let rows = scene.ledger_rows();
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        assert!(scene.witness.unseated());
        assert!(scene.witness.pending().is_some(), "the start is kept");
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");

        // The binding's row holds more than the pending start's count, on
        // level counts: not a start that was never recorded, so it is not
        // rolled back either.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a row above the pending start").await;
        let item = scene.move_item(&item).await;
        scene.witness.refuse_next("start_committed");
        let refused = try_decide(&scene, &binding, &item, 0);
        assert!(
            matches!(refused, Err(AttentionLedgerError::ContinuityWitness { .. })),
            "{refused:?}"
        );
        let conn = scene.raw();
        conn.execute(
            "UPDATE workgraph_attention_weighing_head SET committed_starts = 0 WHERE id = 1",
            [],
        )
        .expect("the count lowered");
        let stored: String = conn
            .query_row(
                "SELECT weighing_json FROM workgraph_attention_weighing WHERE binding_id = ?1",
                rusqlite::params![binding.binding_id.as_str()],
                |row| row.get(0),
            )
            .expect("the stored record");
        let mut record: serde_json::Value =
            serde_json::from_str(&stored).expect("the stored record is JSON");
        assert_eq!(record["starts"], serde_json::json!(1));
        record["starts"] = serde_json::json!(2);
        let written = conn
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = ?1 WHERE binding_id = ?2",
                rusqlite::params![record.to_string(), binding.binding_id.as_str()],
            )
            .expect("the row raised above the start's count");
        assert_eq!(written, 1);
        drop(conn);
        let scene = scene.reopen();
        let rows = scene.ledger_rows();
        assert_eq!(
            scene.decide(&binding, &item, 1),
            AttentionTurnStartDecision::ContinuityNotCarried
        );
        assert!(scene.witness.unseated());
        assert!(scene.witness.pending().is_some(), "the start is kept");
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");
    }

    /// A LATER START ONLY READS. The first start of a host that opted in
    /// creates the ledger with its witness enrolled, which writes. Every
    /// later start of an enrolled ledger the witness carries is answered
    /// from a read: while another connection holds the file's write lock,
    /// the creation for an opted-in host, the settling reading and the
    /// start's one answer all return at once, no settling reading is asked
    /// of the witness and nothing is written. That is the settled ledger:
    /// level counts, nothing announced and uncounted, no start pending. A
    /// start of a ledger the witness does not carry, or with a start
    /// pending, takes the write lock once for its settling reading. And it
    /// is the rows' witness, which says whether it holds a pending start:
    /// a witness that keeps the trait's provided answer is asked its
    /// settling reading at every start (the row at the end of this module).
    #[tokio::test]
    async fn attention_later_host_start_of_an_enrolled_settled_ledger_only_reads() {
        use crate::store::AttentionLedgerHostStartOutcome as Outcome;

        let scene = Durable::new(false);
        let first = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(matches!(first, Ok(Outcome::Taken)), "{first:?}");
        let (item, binding) = scene.goal("a turn that ran before the restart").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene
            .complete(&binding, item.revision, 0)
            .expect("the turn's completion");
        assert_eq!(head_counts(&scene), (1, 1));
        assert_eq!(scene.witness.counts(), (1, 1));

        let scene = scene.reopen();
        let rows = scene.ledger_rows();
        let calls = scene.witness.calls();
        let holder = scene.raw();
        holder
            .execute_batch("BEGIN IMMEDIATE")
            .expect("another connection holds the write lock");

        let found = scene.store.ensure_attention_weighing_ledger_enrolled();
        assert!(
            matches!(found, Ok(AttentionEnrolledLedger::Existed)),
            "behind the held write lock: {found:?}"
        );
        let settled = scene.store.settle_attention_continuity();
        assert!(
            matches!(settled, Ok(true)),
            "behind the held write lock: {settled:?}"
        );
        let later = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(
            matches!(later, Ok(Outcome::Taken)),
            "behind the held write lock: {later:?}"
        );
        assert_eq!(
            scene.witness.calls(),
            calls,
            "no settling reading was asked of the witness"
        );

        holder.execute_batch("ROLLBACK").expect("the lock let go");
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");
        assert_eq!(head_counts(&scene), (1, 1));
        assert_eq!(scene.witness.counts(), (1, 1));
    }

    /// A START THAT GOES ON WITH ATTENTION TURNS CLOSED SAYS SO, TYPED. For
    /// a host that opted in, three states of the ledger are not a failure
    /// of the start and are not "taken" either: a ledger that exists with
    /// no witness enrolled, a ledger created closed over the rows of an
    /// earlier one, and a ledger the witness does not carry. Each is
    /// answered with its own reason. What fails the start is answered as a
    /// refusal, in words an operator can read: no witness on the handle, a
    /// witness that refused the enrollment, a ledger of a later version.
    #[tokio::test]
    async fn attention_host_start_that_goes_on_closed_says_why_typed() {
        use crate::store::AttentionLedgerHostStartOutcome as Outcome;
        use crate::store::AttentionTurnsClosed as Closed;

        // A ledger that exists with no witness enrolled.
        let dir = tempfile::tempdir().expect("temporary directory");
        let bare = SqliteWorkGraphStore::open(Durable::path(&dir)).expect("open");
        assert_eq!(
            bare.ensure_attention_weighing_ledger()
                .expect("the plain creation"),
            AttentionLedgerCreation::CreatedClosed {
                witness_refusal: None
            }
        );
        let unheld = bare.start_attention_ledger_for_an_opted_in_host();
        assert!(
            matches!(unheld, Err(AttentionLedgerNotEnrolled::NoWitnessHeld)),
            "{unheld:?}"
        );
        drop(bare);
        let held = Durable::over(dir, Arc::new(KeptWitness::default()));
        for start in 0..2 {
            let closed = held.store.start_attention_ledger_for_an_opted_in_host();
            assert!(
                matches!(
                    closed,
                    Ok(Outcome::TakenAttentionTurnsClosed {
                        reason: Closed::LedgerExistsClosed
                    })
                ),
                "start {start}: {closed:?}"
            );
        }

        // A ledger created closed over the rows of an earlier one; the next
        // start finds it closed.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its head lost").await;
        scene.start_a_turn(&binding, &item).await;
        scene
            .raw()
            .execute("DELETE FROM workgraph_attention_weighing_head", [])
            .expect("the head removed");
        let scene = scene.reopen();
        let first = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(
            matches!(
                first,
                Ok(Outcome::TakenAttentionTurnsClosed {
                    reason: Closed::LedgerCreatedClosedOverEarlierRows
                })
            ),
            "{first:?}"
        );
        let next = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(
            matches!(
                next,
                Ok(Outcome::TakenAttentionTurnsClosed {
                    reason: Closed::LedgerExistsClosed
                })
            ),
            "{next:?}"
        );

        // A ledger a witness is enrolled for and does not carry: the
        // witness the store holds is of another ledger.
        let scene = Durable::new(true);
        let head = scene.store.attention_ledger_head().expect("the head");
        scene.witness.seat_on(&AttentionLedgerHeadFacts {
            store_identity: "another ledger".to_string(),
            ..head
        });
        for start in 0..2 {
            let not_carried = scene.store.start_attention_ledger_for_an_opted_in_host();
            assert!(
                matches!(
                    not_carried,
                    Ok(Outcome::TakenAttentionTurnsClosed {
                        reason: Closed::ContinuityNotCarried
                    })
                ),
                "start {start}: {not_carried:?}"
            );
        }

        // What fails the start, in the refusal's own words.
        let scene = Durable::new(false);
        scene.witness.refuse_next("enroll");
        let refused = scene.store.start_attention_ledger_for_an_opted_in_host();
        let refusal = refused.expect_err("a refused enrollment fails the start");
        assert!(
            matches!(&refusal, AttentionLedgerNotEnrolled::WitnessRefused { .. }),
            "{refusal:?}"
        );
        assert!(
            refusal.to_string().contains("the row made enroll fail"),
            "{refusal}"
        );
        let taken = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(matches!(taken, Ok(Outcome::Taken)), "{taken:?}");
        scene
            .raw()
            .execute(
                "UPDATE meerkat_schema SET version = 3
                  WHERE domain = 'workgraph-attention-weighing'",
                [],
            )
            .expect("a later ledger version");
        let scene = scene.reopen();
        let later = scene.store.start_attention_ledger_for_an_opted_in_host();
        let refusal = later.expect_err("a ledger of a later version fails the start");
        assert!(
            matches!(
                &refusal,
                AttentionLedgerNotEnrolled::UnknownVersion { version: 3 }
            ),
            "{refusal:?}"
        );
        assert!(refusal.to_string().contains("version 3"), "{refusal}");
    }

    /// The trigger a row uses to cut the head's write after a start's
    /// intent was made.
    const HEAD_WRITE_CUT: &str = "CREATE TRIGGER the_row_cuts_the_head_write
         BEFORE UPDATE ON workgraph_attention_weighing_head
         BEGIN SELECT RAISE(ABORT, 'the row cuts the head write'); END;";

    /// A HOST START WITH A START THE SETTLING CANNOT SETTLE GOES ON CLOSED.
    /// The witness holds a pending start, the binding's row holds that
    /// start and the two counts of starts are level: the reading that
    /// settles nothing carries the ledger, and the settling reading of the
    /// same moment unseats the witness. A pending start is not "nothing to
    /// settle": the start goes to the settling reading and answers that
    /// attention turns are closed because continuity is not carried, never
    /// "taken".
    #[tokio::test]
    async fn attention_host_start_with_a_start_it_cannot_settle_goes_on_closed() {
        use crate::store::AttentionLedgerHostStartOutcome as Outcome;
        use crate::store::AttentionTurnsClosed as Closed;

        let scene = Durable::new(true);
        let (item, binding) = scene
            .goal("a start nobody can settle, at a host's start")
            .await;
        let item = scene.move_item(&item).await;
        scene.witness.refuse_next("start_committed");
        let refused = try_decide(&scene, &binding, &item, 0);
        assert!(
            matches!(refused, Err(AttentionLedgerError::ContinuityWitness { .. })),
            "{refused:?}"
        );
        scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing_head SET committed_starts = 0 WHERE id = 1",
                [],
            )
            .expect("the count lowered");
        let scene = scene.reopen();
        let rows = scene.ledger_rows();
        assert!(scene.witness.pending().is_some());

        let start = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(
            matches!(
                start,
                Ok(Outcome::TakenAttentionTurnsClosed {
                    reason: Closed::ContinuityNotCarried
                })
            ),
            "{start:?}"
        );
        assert!(scene.witness.unseated());
        assert!(scene.witness.pending().is_some(), "the start is kept");
        let settled = scene.store.settle_attention_continuity();
        assert!(matches!(settled, Ok(false)), "{settled:?}");
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");
    }

    /// A HOST START CLEARS A START INTENT THE LEDGER NEVER COMMITTED. The
    /// process died between the witness's intent and the ledger's commit:
    /// the binding's row does not hold the start and the counts are level.
    /// The reading that settles nothing and the settling reading agree
    /// that the ledger is carried; the start still goes to the settling
    /// reading, which rolls the intent back, so nothing is left pending
    /// after a host's start and the owed turn then starts.
    #[tokio::test]
    async fn attention_host_start_clears_a_start_intent_the_ledger_never_committed() {
        use crate::store::AttentionLedgerHostStartOutcome as Outcome;

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a start cut before its commit").await;
        let item = scene.move_item(&item).await;
        scene.raw().execute_batch(HEAD_WRITE_CUT).expect("the cut");
        scene.witness.refuse_next("start_not_committed");
        let died = try_decide(&scene, &binding, &item, 0);
        assert!(
            matches!(died, Err(AttentionLedgerError::Store(_))),
            "{died:?}"
        );
        scene
            .raw()
            .execute_batch("DROP TRIGGER the_row_cuts_the_head_write;")
            .expect("the cut removed");
        assert!(
            scene.witness.pending().is_some(),
            "the intent stays, as when the process died"
        );
        assert_eq!(head_counts(&scene), (0, 0));

        let scene = scene.reopen();
        let rows = scene.ledger_rows();
        let start = scene.store.start_attention_ledger_for_an_opted_in_host();
        assert!(matches!(start, Ok(Outcome::Taken)), "{start:?}");
        assert_eq!(
            scene.witness.pending(),
            None,
            "the settling reading of the start rolled the intent back"
        );
        assert!(
            scene.witness.calls().ends_with("reading"),
            "{}",
            scene.witness.calls()
        );
        assert!(!scene.witness.unseated());
        assert_eq!(scene.ledger_rows(), rows, "nothing is written");
        assert_eq!(
            scene.decide(&binding, &item, 0),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
    }

    /// A witness that cannot say whether it holds a pending start: it hands
    /// every call to the rows' witness and keeps the trait's provided
    /// answer to `start_pending`.
    struct CannotSayWitness(Arc<KeptWitness>);

    impl AttentionContinuityWitness for CannotSayWitness {
        fn reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading {
            self.0.reading(ledger)
        }

        fn observed_reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading {
            self.0.observed_reading(ledger)
        }

        fn intend_start(
            &self,
            attempt: &AttentionAttemptId,
            ledger_starts_after: u64,
        ) -> Result<(), String> {
            self.0.intend_start(attempt, ledger_starts_after)
        }

        fn start_committed(
            &self,
            attempt: &AttentionAttemptId,
            ledger_starts_after: u64,
        ) -> Result<(), String> {
            self.0.start_committed(attempt, ledger_starts_after)
        }

        fn start_not_committed(&self, attempt: &AttentionAttemptId) {
            self.0.start_not_committed(attempt);
        }

        fn intend_resolution(&self, ledger_resolutions_after: u64) -> Result<(), String> {
            self.0.intend_resolution(ledger_resolutions_after)
        }

        fn resolutions_committed(&self, ledger_resolutions_after: u64) -> Result<(), String> {
            self.0.resolutions_committed(ledger_resolutions_after)
        }

        fn resolution_not_committed(&self, ledger_resolutions_after: u64) {
            self.0.resolution_not_committed(ledger_resolutions_after);
        }

        fn enroll(&self, store_identity: &str) -> Result<(), String> {
            self.0.enroll(store_identity)
        }

        fn reseat(&self, head: &AttentionLedgerHeadFacts) -> Result<(), String> {
            self.0.reseat(head)
        }
    }

    /// A WITNESS THAT CANNOT SAY IS ASKED ITS SETTLING READING. The trait's
    /// provided answer to "is a start pending" is that the witness cannot
    /// say. Under such a witness the read-first answer is never taken: the
    /// first start and every later start of a settled ledger ask the
    /// settling reading, inside a write transaction, and answer what it
    /// says. "A later start only reads" is true of a witness that answers
    /// the question, and of no other.
    #[tokio::test]
    async fn attention_host_start_with_a_witness_that_cannot_say_asks_the_settling_reading() {
        use crate::store::AttentionLedgerHostStartOutcome as Outcome;

        let dir = tempfile::tempdir().expect("temporary directory");
        let kept = Arc::new(KeptWitness::default());
        let store = SqliteWorkGraphStore::open(Durable::path(&dir)).expect("open");
        store
            .hold_attention_continuity_witness(Arc::new(CannotSayWitness(kept.clone())))
            .expect("the store takes its witness");

        let first = store.start_attention_ledger_for_an_opted_in_host();
        assert!(matches!(first, Ok(Outcome::Taken)), "{first:?}");
        assert_eq!(kept.calls(), "enroll reading");
        assert_eq!(kept.pending(), None);

        for later_start in 1..=2 {
            let later = store.start_attention_ledger_for_an_opted_in_host();
            assert!(
                matches!(later, Ok(Outcome::Taken)),
                "later start {later_start}: {later:?}"
            );
            assert_eq!(
                kept.calls(),
                format!("enroll reading{}", " reading".repeat(later_start)),
                "later start {later_start}: the settling reading is asked"
            );
        }
        let settled = store.settle_attention_continuity();
        assert!(matches!(settled, Ok(true)), "{settled:?}");
        assert_eq!(kept.calls(), "enroll reading reading reading reading");
    }

    // --- the mark of an item write, made in the write's own transaction ---

    /// The host's operator, as the rows' item writes name it.
    fn operator() -> AttentionWriter {
        AttentionWriter::HostOperator {
            principal: "operator".to_string(),
        }
    }

    /// What an item write by `writer` carries for the ledger.
    fn written_by(writer: AttentionWriter) -> AttentionItemWriteMark {
        AttentionItemWriteMark::new(
            AttentionWriteAttribution::AnotherThanAPursuer { writer },
            Utc::now(),
        )
    }

    /// What an item write carries when its commit's origin names nobody.
    fn written_by_nobody_named() -> AttentionItemWriteMark {
        AttentionItemWriteMark::new(AttentionWriteAttribution::NotStated, Utc::now())
    }

    /// A rename of the item as the service makes one, nothing stored: the
    /// item to write and its event.
    fn renamed(item: &WorkItem) -> (WorkItem, WorkGraphEvent) {
        WorkGraphMachine::update_item(
            item.clone(),
            UpdateWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                title: Some(format!("{} (renamed)", item.title)),
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: None,
                not_before: None,
                snoozed_until: None,
                finish_by: None,
                external_refs: Vec::new(),
            },
            Utc::now(),
        )
        .expect("the rename")
    }

    /// The store's item-moving methods that take what the write carries.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ItemWriteSite {
        Update,
        UpdateWithAttention,
        Claim,
        Readiness,
    }

    /// The claim comes last: a claim made at the gate observes the item's
    /// readiness itself and leaves a later observation nothing to record.
    const ITEM_WRITE_SITES: [ItemWriteSite; 4] = [
        ItemWriteSite::Update,
        ItemWriteSite::UpdateWithAttention,
        ItemWriteSite::Readiness,
        ItemWriteSite::Claim,
    ];

    /// One write that moves `item` through `site`, carrying `mark`: the
    /// item as the store answered it. `gate` is the time the item waits
    /// for, which the readiness observation is made at.
    async fn write_item_through(
        store: &dyn WorkGraphStore,
        site: ItemWriteSite,
        item: &WorkItem,
        gate: DateTime<Utc>,
        mark: AttentionItemWriteMark,
    ) -> Result<WorkItem, AttentionMarkedWriteError> {
        match site {
            ItemWriteSite::Update => {
                let (next, event) = renamed(item);
                store
                    .update_item_cas_written_by(next, item.revision, event, mark)
                    .await
            }
            ItemWriteSite::UpdateWithAttention => {
                let (next, event) = renamed(item);
                store
                    .update_item_and_attention_cas_written_by(
                        next,
                        item.revision,
                        event,
                        Vec::new(),
                        mark,
                    )
                    .await
            }
            ItemWriteSite::Claim => store
                .claim_item_atomically_written_by(
                    &item.realm_id,
                    &item.namespace,
                    ClaimWorkItemRequest {
                        id: item.id.clone(),
                        realm_id: None,
                        namespace: None,
                        expected_revision: item.revision,
                        owner: WorkOwner::new(
                            WorkOwnerKey::agent("another-writer").expect("owner key"),
                        ),
                        lease_seconds: Some(3600),
                        lease_expires_at: None,
                    },
                    gate,
                    mark,
                )
                .await
                .map(|claimed| claimed.expect("the claim is admitted")),
            ItemWriteSite::Readiness => store
                .observe_readiness_atomically_written_by(
                    &item.realm_id,
                    &item.namespace,
                    ObserveReadinessRequest {
                        id: item.id.clone(),
                        realm_id: None,
                        namespace: None,
                        expected_revision: item.revision,
                        observed_at: gate,
                    },
                    mark,
                )
                .await
                .map(|observed| observed.expect("the readiness is observed")),
        }
    }

    impl Durable {
        /// A goal that waits for `gate`, so that a readiness observation at
        /// `gate` moves it.
        async fn gated_goal(
            &self,
            title: &str,
            gate: DateTime<Utc>,
        ) -> (WorkItem, WorkAttentionBinding) {
            let goal = self
                .service
                .create_goal(GoalCreateRequest {
                    not_before: Some(gate),
                    ..goal_request(title, WorkAttentionMode::Pursue, session_target())
                })
                .await
                .expect("create goal");
            (goal.item, goal.attention)
        }

        /// A store object over the same file that holds no witness: the
        /// handle of a host that did not opt in.
        fn handle_with_no_witness(&self) -> SqliteWorkGraphStore {
            SqliteWorkGraphStore::open(Self::path(&self.dir)).expect("open")
        }

        /// The item as a second store object over the same file reads it:
        /// a read that does not pass through the object that made a call.
        async fn item_read_again(&self, item: &WorkItem) -> WorkItem {
            self.handle_with_no_witness()
                .get_item(&item.realm_id, &item.namespace, &item.id)
                .await
                .expect("the second store object's read")
                .expect("the item")
        }
    }

    /// A WRITE THAT WAS ANSWERED IS MARKED WHEN THE PROCESS DIES RIGHT AFTER
    /// THE ANSWER. At each of the store's item-moving methods that take
    /// what the write carries: a start is outstanding, the operator's write
    /// is answered, and the store object is dropped with no further call.
    /// The file, opened again, holds the mark at exactly the revision the
    /// write made, beside the operator's name, and neither count of the
    /// ledger's head moved.
    #[tokio::test]
    async fn attention_item_write_and_its_mark_are_one_commit_at_every_item_moving_site() {
        use attention_dsl::AttentionWeighingRecord as Record;

        for site in ITEM_WRITE_SITES {
            let scene = Durable::new(true);
            let gate = Utc::now() + Duration::hours(1);
            let (item, binding) = scene.gated_goal("answered, then killed", gate).await;
            let item = scene.start_a_turn(&binding, &item).await;
            let started = scene.row(&binding).expect("row");
            let counts = head_counts(&scene);

            let written = write_item_through(
                scene.store.as_ref(),
                site,
                &item,
                gate,
                written_by(operator()),
            )
            .await;
            assert!(written.is_ok(), "{site:?}: the write: {written:?}");
            let written = written.expect("the write");
            assert!(
                written.revision > item.revision,
                "{site:?}: the write moves the item"
            );

            // Nothing is called between the answer and the end of the process.
            let scene = scene.reopen();
            let row = scene.row(&binding).expect("row");
            assert_eq!(
                row.weighing,
                AttentionWeighing {
                    marked_item_revision: written.revision,
                    ..started.weighing
                },
                "{site:?}: the mark stands at the revision the write made"
            );
            assert_eq!(row.weighing.record, Record::Started);
            assert_eq!(
                row.marked_by,
                Some(operator()),
                "{site:?}: beside its writer"
            );
            assert_eq!(row.row_revision, started.row_revision + 1);
            assert_eq!(
                head_counts(&scene),
                counts,
                "{site:?}: no count of the head moved"
            );
            assert_eq!(scene.item(&item).await.revision, written.revision);
        }
    }

    /// A HOST THAT DID NOT OPT IN WRITES NOTHING TO A LEDGER THROUGH AN ITEM
    /// WRITE, AND A WRITE THAT CARRIES NO MARK MARKS NOTHING. Over a file
    /// whose ledger holds an outstanding start: a store object that holds
    /// no continuity witness moves the item with the operator named, at
    /// every site, and the ledger's rows and head are byte for byte what
    /// they were; so are they after the plain item-moving methods on the
    /// handle that holds the witness. Nothing is filled in afterwards for
    /// those writes: the next write that carries a mark is marked at its
    /// own revision.
    #[tokio::test]
    async fn attention_item_write_marks_nothing_without_the_hosts_witness_or_without_a_mark() {
        let scene = Durable::new(true);
        let gate = Utc::now() + Duration::hours(1);
        let (item, binding) = scene
            .gated_goal("moved by a host that did not opt in", gate)
            .await;
        let mut item = scene.start_a_turn(&binding, &item).await;
        let rows = scene.ledger_rows();
        let started = scene.row(&binding).expect("row");
        let counts = head_counts(&scene);

        let not_opted_in = scene.handle_with_no_witness();
        assert!(!not_opted_in.holds_attention_continuity_witness());
        for site in ITEM_WRITE_SITES {
            let written =
                write_item_through(&not_opted_in, site, &item, gate, written_by(operator())).await;
            assert!(written.is_ok(), "{site:?}: the write: {written:?}");
            let written = written.expect("the write");
            assert!(
                written.revision > item.revision,
                "{site:?}: the write stands"
            );
            item = written;
            assert_eq!(scene.ledger_rows(), rows, "{site:?}: no row was written");
            assert_eq!(scene.row(&binding), Some(started.clone()));
            assert_eq!(head_counts(&scene), counts);
        }
        drop(not_opted_in);

        // The plain methods, on the handle that holds the witness.
        let (next, event) = renamed(&item);
        let item = scene
            .store
            .update_item_cas(next, item.revision, event)
            .await
            .expect("the plain write");
        let (next, event) = renamed(&item);
        let item = scene
            .store
            .update_item_and_attention_cas(next, item.revision, event, Vec::new())
            .await
            .expect("the plain write with no binding update");
        assert_eq!(
            scene.ledger_rows(),
            rows,
            "a write that carries no mark marks nothing"
        );

        // A file with no ledger takes the write and has no ledger after it.
        let bare = Durable::new(false);
        let (bare_item, bare_binding) = bare.goal("no ledger").await;
        let moved = write_item_through(
            bare.store.as_ref(),
            ItemWriteSite::Update,
            &bare_item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the write");
        assert_eq!(moved.revision, bare_item.revision + 1);
        assert!(matches!(
            bare.store.attention_ledger_row(
                &bare_binding.work_ref.realm_id,
                &bare_binding.work_ref.namespace,
                &bare_binding.binding_id,
            ),
            Err(AttentionLedgerError::NoLedger)
        ));
        // And through a handle that holds no witness: the file has no table
        // of a ledger and no schema domain of one, before and after.
        let ledger_objects = |scene: &Durable| -> (i64, i64) {
            let conn = scene.raw();
            let tables = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master
                      WHERE name LIKE 'workgraph_attention_weighing%'",
                    [],
                    |row| row.get(0),
                )
                .expect("the catalog");
            let domains = conn
                .query_row(
                    "SELECT COUNT(*) FROM meerkat_schema
                      WHERE domain = 'workgraph-attention-weighing'",
                    [],
                    |row| row.get(0),
                )
                .expect("the schema ledger");
            (tables, domains)
        };
        assert_eq!(ledger_objects(&bare), (0, 0));
        let again = write_item_through(
            &bare.handle_with_no_witness(),
            ItemWriteSite::Update,
            &moved,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the write");
        assert_eq!(again.revision, moved.revision + 1);
        assert_eq!(ledger_objects(&bare), (0, 0));

        // Nothing was filled in for the writes above: the next marked write
        // is marked at its own revision.
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the marked write");
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing.marked_item_revision, written.revision);
        assert_eq!(row.marked_by, Some(operator()));
        assert_eq!(row.row_revision, started.row_revision + 1);
    }

    /// THE MARK IS AT THE REVISION THE WRITE MADE, AND A LATER WRITE BY THE
    /// TARGET OR BY NOBODY NAMED LEAVES IT. While a start is outstanding a
    /// member's write is marked at its revision beside the member's name.
    /// A later write by the binding's own target, and one whose origin
    /// names nobody, are answered and leave the record and the name as
    /// they were: the machine has no arm for them, the refusal is said in
    /// the log and the item write stands. The member's write made once
    /// more over the revision it was made over is refused as stale and
    /// marks nothing. The operator's later write moves the mark to its own
    /// revision and name, and a mark of that same write sent once more by
    /// the separate call is refused by the machine: one write, one mark.
    #[tokio::test]
    async fn attention_item_write_mark_is_exact_and_is_left_by_the_targets_and_unnamed_writes() {
        let scene = Durable::new(true);
        let gate = Utc::now() + Duration::hours(1);
        let (item, binding) = scene.goal("several writers").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let store: &dyn WorkGraphStore = scene.store.as_ref();

        let by_the_member = write_item_through(
            store,
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(another_member()),
        )
        .await
        .expect("the member's write");
        let marked = scene.row(&binding).expect("row");
        assert_eq!(marked.weighing.marked_item_revision, by_the_member.revision);
        assert_eq!(marked.marked_by, Some(another_member()));

        let target = AttentionWriter::Member(binding.target.owner_key().expect("target key"));
        let by_the_target = write_item_through(
            store,
            ItemWriteSite::Update,
            &by_the_member,
            gate,
            written_by(target),
        )
        .await
        .expect("the target's write stands");
        assert_eq!(by_the_target.revision, by_the_member.revision + 1);
        assert_eq!(scene.row(&binding), Some(marked.clone()));

        let by_nobody = write_item_through(
            store,
            ItemWriteSite::Update,
            &by_the_target,
            gate,
            written_by_nobody_named(),
        )
        .await
        .expect("the unnamed write stands");
        assert_eq!(by_nobody.revision, by_the_target.revision + 1);
        assert_eq!(scene.row(&binding), Some(marked.clone()));

        // The member's write made once more over the revision it was made
        // over: the store refuses it as stale, and nothing is marked for it.
        let told_again = renamed(&by_the_member);
        let stale = store
            .update_item_cas_written_by(
                told_again.0,
                by_the_member.revision,
                told_again.1,
                written_by(another_member()),
            )
            .await;
        assert!(
            matches!(
                stale,
                Err(AttentionMarkedWriteError::Write(
                    WorkGraphError::StaleRevision { .. }
                ))
            ),
            "{stale:?}"
        );
        assert_eq!(scene.row(&binding), Some(marked.clone()));

        let by_the_operator = write_item_through(
            store,
            ItemWriteSite::Update,
            &by_nobody,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the operator's write");
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing.marked_item_revision, by_the_operator.revision);
        assert_eq!(row.marked_by, Some(operator()));
        assert_eq!(row.row_revision, marked.row_revision + 1);

        // After a restart the mark stands, and a mark of the same revision
        // sent again by the separate call is refused by the machine and
        // leaves the row; so does the same write made again over the
        // revision it was made over.
        let scene = scene.reopen();
        assert_eq!(scene.row(&binding), Some(row.clone()));
        assert!(
            scene
                .mark_written_by(
                    &binding,
                    AttentionWriteAttribution::AnotherThanAPursuer { writer: operator() },
                )
                .as_ref()
                .is_err_and(machine_refused_through_the_store),
            "the mark is never lowered and never made twice"
        );
        let again = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &by_nobody,
            gate,
            written_by(operator()),
        )
        .await;
        assert!(
            matches!(
                again,
                Err(AttentionMarkedWriteError::Write(
                    WorkGraphError::StaleRevision { .. }
                ))
            ),
            "{again:?}"
        );
        assert_eq!(scene.row(&binding), Some(row));
    }

    /// A LEDGER THAT IS CLOSED IS MARKED; A LEDGER OF A LATER VERSION, A ROW
    /// OF ANOTHER EPOCH AND A RE-CREATED ITEM GET NOTHING. A ledger created
    /// on a handle with no witness has none enrolled: a write through a
    /// handle that holds one still takes the record of a binding back to
    /// never weighed, as the mark does. After a declared restore every row
    /// is of an older epoch and the machine takes no mark for it. The
    /// binding of a re-created goal begins unresolved and takes none. Under
    /// a later version stamp nothing of the ledger is read or written.
    /// Every one of those writes is answered and moves its item.
    #[tokio::test]
    async fn attention_item_write_marks_a_closed_ledger_and_nothing_it_cannot_trust() {
        use attention_dsl::AttentionWeighingRecord as Record;

        let gate = Utc::now() + Duration::hours(1);

        // A ledger with no witness enrolled.
        let dir = tempfile::tempdir().expect("temporary directory");
        let bare = SqliteWorkGraphStore::open(Durable::path(&dir)).expect("open");
        let created = bare.ensure_attention_weighing_ledger();
        assert!(
            matches!(created, Ok(AttentionLedgerCreation::CreatedClosed { .. })),
            "{created:?}"
        );
        drop(bare);
        let scene = Durable::over(dir, Arc::new(KeptWitness::default()));
        let (item, binding) = scene.goal("on a closed ledger").await;
        let baselined = scene.row(&binding).expect("row");
        assert_eq!(baselined.weighing, baselined_at(item.revision));
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the write");
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing.record, Record::NeverWeighed);
        assert_eq!(row.row_revision, baselined.row_revision + 1);
        assert_eq!(scene.item(&item).await.revision, written.revision);

        // A row of another epoch.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("put back from a copy").await;
        let item = scene.start_a_turn(&binding, &item).await;
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        let rows = scene.ledger_rows();
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the write stands");
        assert_eq!(written.revision, item.revision + 1);
        assert_eq!(
            scene.ledger_rows(),
            rows,
            "a row of another epoch takes no mark"
        );

        // A re-created goal.
        let recreated = scene
            .service
            .recreate_goal(goal_request(
                "re-created",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("recreate goal");
        let rows = scene.ledger_rows();
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &recreated.item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the write stands");
        assert_eq!(written.revision, recreated.item.revision + 1);
        assert_eq!(scene.ledger_rows(), rows, "a re-created item takes no mark");

        // A ledger of a later version, and one of an earlier version that no
        // creating call has migrated: nothing of either is read or written,
        // and the entry migrates nothing.
        let supported = super::ATTENTION_WEIGHING_DOMAIN.supported_version();
        for stamped in [supported + 1, supported - 1] {
            let scene = Durable::new(true);
            let (item, binding) = scene.goal("beside a ledger of another version").await;
            let item = scene.start_a_turn(&binding, &item).await;
            let rows = scene.ledger_rows();
            scene
                .raw()
                .execute(
                    "UPDATE meerkat_schema SET version = ?1
                      WHERE domain = 'workgraph-attention-weighing'",
                    [stamped],
                )
                .expect("another ledger version");
            let scene = scene.reopen();
            let written = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                written_by(operator()),
            )
            .await
            .expect("the write stands");
            assert_eq!(written.revision, item.revision + 1);
            assert_eq!(
                scene.ledger_rows(),
                rows,
                "version {stamped}: no row is written into a ledger of another version"
            );
            let version: i64 = scene
                .raw()
                .query_row(
                    "SELECT version FROM meerkat_schema
                      WHERE domain = 'workgraph-attention-weighing'",
                    [],
                    |row| row.get(0),
                )
                .expect("the ledger's version");
            assert_eq!(version, stamped, "the write migrates nothing");
        }

        // A write whose origin names nobody, over a record that stands at a
        // revision: the record goes back to never weighed, as the separate
        // unnamed mark takes it, and it names nobody.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("written by nobody named").await;
        let baselined = scene.row(&binding).expect("row");
        assert_eq!(baselined.weighing, baselined_at(item.revision));
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by_nobody_named(),
        )
        .await
        .expect("the write");
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing.record, Record::NeverWeighed);
        assert_eq!(row.marked_by, None);
        // Told once more by the separate call: nothing changes.
        scene
            .mark_unattributed(&binding)
            .expect("the unnamed mark of a record never weighed");
        let again = scene.row(&binding).expect("row");
        assert_eq!(again.weighing, row.weighing);
        assert_eq!(scene.item(&item).await.revision, written.revision);
    }

    /// A WRITE THAT OWES A MARK IS NOT COMMITTED WITHOUT IT, AND THE THREE
    /// ANSWERS ARE THREE TYPES. Two bindings pursue one item. The record of
    /// the one that is read last is damaged in the file. A write that
    /// carries a mark is then answered `MarkNotMade` naming that binding,
    /// and nothing of it is in the file: the item, read back by a second
    /// store object, stands whole at its revision under its old name, and
    /// the other binding's record, which the same transaction had
    /// already marked, is as it was. The plain method still makes the
    /// write: no ledger fails it. With the ledger's row table gone the
    /// answer is the store's own error, a type apart. A ledger head that
    /// does not read answers `MarkNotMade` naming no binding, and the
    /// plain method still writes. With the record put
    /// back the write is made and both records take the mark. A damaged
    /// record of a binding that was superseded owes no mark and fails no
    /// write.
    #[tokio::test]
    async fn attention_item_write_whose_mark_cannot_be_made_is_not_committed() {
        use attention_dsl::AttentionWeighingRecord as Record;

        fn set_record(scene: &Durable, binding: &WorkAttentionBinding, weighing_json: &str) {
            let changed = scene
                .raw()
                .execute(
                    "UPDATE workgraph_attention_weighing SET weighing_json = ?1
                      WHERE binding_id = ?2",
                    rusqlite::params![weighing_json, binding.binding_id.as_str()],
                )
                .expect("the record");
            assert_eq!(changed, 1);
        }
        fn stored_record(scene: &Durable, binding: &WorkAttentionBinding) -> String {
            scene
                .raw()
                .query_row(
                    "SELECT weighing_json FROM workgraph_attention_weighing
                      WHERE binding_id = ?1",
                    [binding.binding_id.as_str()],
                    |row| row.get(0),
                )
                .expect("the record")
        }

        let scene = Durable::new(true);
        let gate = Utc::now() + Duration::hours(1);
        let (item, one) = scene.goal("two pursuers").await;
        let other = scene.bind(&item, session_target()).await;
        let item = scene.item(&item).await;
        // The entry reads the item's records in the order of their bindings.
        let (read_first, read_last) = if one.binding_id.as_str() < other.binding_id.as_str() {
            (&one, &other)
        } else {
            (&other, &one)
        };
        for binding in [read_first, read_last] {
            assert_eq!(
                scene.row(binding).expect("row").weighing.record,
                Record::Baselined
            );
        }
        let intact = stored_record(&scene, read_last);
        set_record(&scene, read_last, "{");
        let rows = scene.ledger_rows();

        let not_made = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(operator()),
        )
        .await;
        assert!(
            matches!(
                &not_made,
                Err(AttentionMarkedWriteError::MarkNotMade { binding_id: Some(binding_id), .. })
                    if binding_id == read_last.binding_id.as_str()
            ),
            "{not_made:?}"
        );
        // Read back by a second store object over the file: the item stands
        // at its revision under its old name, whole.
        assert_eq!(
            scene.item_read_again(&item).await,
            item,
            "the write was not made"
        );
        assert_eq!(
            scene.ledger_rows(),
            rows,
            "and the mark the same transaction made for the other binding is not there"
        );

        // The plain method is never failed by a ledger.
        let (next, event) = renamed(&item);
        let item = scene
            .store
            .update_item_cas(next, item.revision, event)
            .await
            .expect("the plain write");
        assert_eq!(scene.ledger_rows(), rows);

        // A storage failure is the store's own error, not `MarkNotMade`.
        let broken = Durable::new(true);
        let (broken_item, _) = broken.goal("the ledger's rows cannot be read").await;
        broken
            .raw()
            .execute("DROP TABLE workgraph_attention_weighing", [])
            .expect("the table is gone");
        let failed = write_item_through(
            broken.store.as_ref(),
            ItemWriteSite::Update,
            &broken_item,
            gate,
            written_by(operator()),
        )
        .await;
        assert!(
            matches!(
                failed,
                Err(AttentionMarkedWriteError::Write(WorkGraphError::Store(_)))
            ),
            "{failed:?}"
        );
        assert_eq!(
            broken.item_read_again(&broken_item).await,
            broken_item,
            "the write was not made"
        );

        // A ledger head that does not read refuses every write that carries
        // a mark, naming no binding; the plain method still writes.
        let headless = Durable::new(true);
        let (head_item, _) = headless.goal("the head does not read").await;
        headless
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing_head SET epoch = 'not a number'",
                [],
            )
            .expect("the head");
        let refused = write_item_through(
            headless.store.as_ref(),
            ItemWriteSite::Update,
            &head_item,
            gate,
            written_by(operator()),
        )
        .await;
        assert!(
            matches!(
                refused,
                Err(AttentionMarkedWriteError::MarkNotMade {
                    binding_id: None,
                    ..
                })
            ),
            "{refused:?}"
        );
        assert_eq!(headless.item_read_again(&head_item).await, head_item);
        let (next, event) = renamed(&head_item);
        headless
            .store
            .update_item_cas(next, head_item.revision, event)
            .await
            .expect("the plain write beside a head that does not read");

        // The record reads again: the write is made and both records take
        // the mark.
        set_record(&scene, read_last, &intact);
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the write");
        assert_eq!(written.revision, item.revision + 1);
        for binding in [read_first, read_last] {
            assert_eq!(
                scene.row(binding).expect("row").weighing.record,
                Record::NeverWeighed
            );
        }

        // A superseded binding takes no mark, so its damaged record owes
        // none: the write is made.
        let (superseded, _) = scene.reassign(read_last, session_target()).await;
        set_record(&scene, &superseded, "{");
        let item = scene.item(&written).await;
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the write beside a superseded binding's damaged record");
        assert_eq!(written.revision, item.revision + 1);
    }

    /// A PROCESS THAT DIES BEFORE THE COMMIT CALL LEAVES NEITHER THE WRITE NOR
    /// THE MARK. The entry is run where the store runs it: inside the
    /// transaction that moved the item, on that transaction's connection.
    /// Inside the transaction the item is at the written revision and the
    /// record carries the mark. The transaction is then let go without its
    /// commit call, which is what a process killed there leaves. The file,
    /// opened again, holds the item at the revision before the write and
    /// the record with no mark. The other half, a kill after the commit,
    /// is the row of the four sites above.
    #[tokio::test]
    async fn attention_item_write_and_its_mark_are_both_gone_without_the_commit() {
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("killed before the commit").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = scene.row(&binding).expect("row");

        let (next, _) = renamed(&item);
        let mut conn = scene.raw();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .expect("the write's transaction");
        let moved = crate::store::update_item_tx(&tx, &next, item.revision).expect("the write");
        assert_eq!(moved, 1);
        super::mark_in_item_write_transaction(
            &tx,
            true,
            &next,
            item.revision,
            &written_by(operator()),
        )
        .expect("the mark");
        let revision: i64 = tx
            .query_row(
                "SELECT revision FROM workgraph_items WHERE item_id = ?1",
                [item.id.as_str()],
                |row| row.get(0),
            )
            .expect("the item inside the transaction");
        assert_eq!(u64::try_from(revision).expect("revision"), next.revision);
        let marked = super::select_ledger_row(
            &tx,
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            binding.binding_id.as_str(),
        )
        .expect("the record inside the transaction")
        .expect("row");
        assert_eq!(marked.weighing.marked_item_revision, next.revision);
        assert_eq!(marked.marked_by, Some(operator()));
        // No commit call: the process ends here.
        drop(tx);
        drop(conn);

        let scene = scene.reopen();
        assert_eq!(scene.item(&item).await.revision, item.revision);
        assert_eq!(scene.row(&binding), Some(started));
    }

    /// TWO WRITES THAT RACE OVER ONE REVISION: ONE IS MADE AND MARKED, THE
    /// OTHER IS REFUSED AND MARKS NOTHING. Two store objects over one file,
    /// each on a thread of its own, move the same item from the same
    /// revision, one for a member and one for the operator. In every race
    /// exactly one write is answered; the other is refused as stale. The
    /// record carries one mark, at the answered write's revision, beside
    /// that write's writer, and was written once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn attention_item_writes_that_race_leave_one_write_and_its_own_mark() {
        let scene = Durable::new(true);
        let gate = Utc::now() + Duration::hours(1);
        let (item, binding) = scene.goal("raced").await;
        let mut item = scene.start_a_turn(&binding, &item).await;
        let second = Arc::new(scene.handle_with_no_witness());
        second
            .hold_attention_continuity_witness(scene.witness.clone())
            .expect("the second store object takes the witness");

        let mut answered_for = [0u32; 2];
        for race in 0..24 {
            let before = scene.row(&binding).expect("row");
            let writers = [another_member(), operator()];
            let stores: [Arc<SqliteWorkGraphStore>; 2] = [scene.store.clone(), second.clone()];
            let mut tasks = Vec::new();
            for (store, writer) in stores.into_iter().zip(writers.clone()) {
                let from = item.clone();
                tasks.push(tokio::spawn(async move {
                    write_item_through(
                        store.as_ref(),
                        ItemWriteSite::Update,
                        &from,
                        gate,
                        written_by(writer),
                    )
                    .await
                }));
            }
            let mut answered = Vec::new();
            let mut neither = Vec::new();
            for (index, task) in tasks.into_iter().enumerate() {
                match task.await.expect("the writer's task") {
                    Ok(written) => answered.push((index, written)),
                    Err(AttentionMarkedWriteError::Write(WorkGraphError::StaleRevision {
                        ..
                    })) => {}
                    Err(other) => neither.push(format!("{other:?}")),
                }
            }
            assert!(
                neither.is_empty(),
                "race {race}: an answer of neither kind: {neither:?}"
            );
            assert_eq!(answered.len(), 1, "race {race}: one write is made");
            let (winner, written) = answered.remove(0);
            answered_for[winner] += 1;
            assert_eq!(written.revision, item.revision + 1);
            let row = scene.row(&binding).expect("row");
            assert_eq!(row.weighing.marked_item_revision, written.revision);
            assert_eq!(row.marked_by, Some(writers[winner].clone()));
            assert_eq!(row.row_revision, before.row_revision + 1);
            item = written;
        }
        assert_eq!(answered_for[0] + answered_for[1], 24);
    }

    /// A STORED BINDING THAT DOES NOT DECODE REFUSES A MARKED WRITE ONLY
    /// THROUGH ITS RECORD, AND ONLY ON ITS ITEM. Two members pursue one
    /// item and the stored binding of one is damaged. While that binding
    /// has its weighing record, the record's own binding cannot be judged:
    /// a write that carries a mark is answered `MarkNotMade` naming the
    /// binding, and nothing is committed: a second store object reads the
    /// item whole as it stood, and the ledger's rows are what they were. A
    /// marked write on another item of the namespace is made.
    ///
    /// With no weighing record the same binding refuses nothing: no marked
    /// write reads it, whatever its body, its item or its status say. The
    /// write is made, the record that reads takes the mark by the ordinary
    /// rule, no record is made for the damaged binding, and a turn start
    /// asked for it starts nothing: it is never dispatched on, and nothing
    /// excuses it.
    #[tokio::test]
    async fn attention_item_write_beside_a_binding_that_does_not_decode() {
        use attention_dsl::AttentionWeighingRecord as Record;

        async fn two_pursuers(
            title: &str,
        ) -> (
            Durable,
            WorkItem,
            WorkAttentionBinding,
            WorkAttentionBinding,
        ) {
            let scene = Durable::new(true);
            let (item, one) = scene.goal(title).await;
            let other = scene.bind(&item, session_target()).await;
            let item = scene.item(&item).await;
            (scene, item, one, other)
        }
        async fn assert_not_made(scene: &Durable, item: &WorkItem, damaged: &WorkAttentionBinding) {
            let rows = scene.ledger_rows();
            let answer = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                item,
                Utc::now(),
                written_by(operator()),
            )
            .await;
            assert!(
                matches!(
                    &answer,
                    Err(AttentionMarkedWriteError::MarkNotMade { binding_id: Some(binding_id), .. })
                        if binding_id == damaged.binding_id.as_str()
                ),
                "{answer:?}"
            );
            assert_eq!(&scene.item_read_again(item).await, item);
            assert_eq!(scene.ledger_rows(), rows);
        }
        /// The operator's write beside a damaged binding with no record is
        /// made: `readable` takes the mark, and the damaged binding gets no
        /// record and no start.
        async fn assert_made_beside(
            scene: &Durable,
            item: &WorkItem,
            readable: &WorkAttentionBinding,
            damaged: &WorkAttentionBinding,
        ) {
            let counts = head_counts(scene);
            let written = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                item,
                Utc::now(),
                written_by(operator()),
            )
            .await
            .expect("the write beside a damaged binding with no record");
            assert_eq!(written.revision, item.revision + 1);
            assert_eq!(scene.item_read_again(item).await, written);
            assert_eq!(
                scene.row(readable).expect("row").weighing.record,
                Record::NeverWeighed,
                "the record that reads takes the mark"
            );
            assert!(has_no_record(scene, damaged));
            assert!(starts_nothing(scene, damaged, &written));
            assert_eq!(head_counts(scene), counts, "no count moved");
        }

        // The damaged binding has its record: refused, on this item only.
        let (scene, item, _, other) = two_pursuers("a binding with a record does not decode").await;
        let (elsewhere, _) = scene.goal("another item of the namespace").await;
        damage_binding_keeping_its_item(&scene, &other);
        assert_not_made(&scene, &item, &other).await;
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &elsewhere,
            Utc::now(),
            written_by(operator()),
        )
        .await
        .expect("a marked write on another item of the namespace");
        assert_eq!(written.revision, elsewhere.revision + 1);

        // It has no record, and its item still reads as this item.
        let (scene, item, one, other) =
            two_pursuers("a binding with no record does not decode").await;
        scene.remove_row(&other);
        damage_binding_keeping_its_item(&scene, &other);
        assert_made_beside(&scene, &item, &one, &other).await;

        // It has no record and is not JSON at all.
        let (scene, item, one, other) = two_pursuers("a binding with no record is not json").await;
        scene.remove_row(&other);
        damage_binding_beyond_json(&scene, &other);
        assert_made_beside(&scene, &item, &one, &other).await;

        // A binding of another item of the namespace that does not decode,
        // with no record.
        for beyond_json in [false, true] {
            let scene = Durable::new(true);
            let (item, own) = scene.goal("this item").await;
            let (_, astray) = scene.goal("another item of the namespace").await;
            scene.remove_row(&astray);
            if beyond_json {
                damage_binding_beyond_json(&scene, &astray);
            } else {
                damage_binding_keeping_its_item(&scene, &astray);
            }
            assert_made_beside(&scene, &item, &own, &astray).await;
        }

        // A binding of this item that was superseded, with no record and
        // not decoding.
        let (scene, item, one, other) = two_pursuers("a superseded binding does not decode").await;
        let (superseded, _) = scene.reassign(&other, session_target()).await;
        scene.remove_row(&superseded);
        damage_binding_keeping_its_item(&scene, &superseded);
        let item = scene.item(&item).await;
        assert_made_beside(&scene, &item, &one, &superseded).await;
    }

    /// Whether the ledger holds no row for `binding`, read from the table.
    fn has_no_record(scene: &Durable, binding: &WorkAttentionBinding) -> bool {
        let rows: i64 = scene
            .raw()
            .query_row(
                "SELECT COUNT(*) FROM workgraph_attention_weighing WHERE binding_id = ?1",
                rusqlite::params![binding.binding_id.as_str()],
                |row| row.get(0),
            )
            .expect("the count of rows");
        rows == 0
    }

    /// Whether a turn start offered for `binding` at the item's revision
    /// starts nothing, whatever else it answers.
    fn starts_nothing(scene: &Durable, binding: &WorkAttentionBinding, item: &WorkItem) -> bool {
        let answer = scene.store.decide_attention_turn_start_at(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
            AttentionTurnStartOffer {
                expected_binding_revision: binding.machine_state.revision,
                projected_item_revision: item.revision,
                offered_starts: 0,
                turn_starts_enabled: true,
                handover_target: TARGET.to_string(),
            },
            Utc::now(),
        );
        !matches!(answer, Ok(AttentionTurnStartDecision::Started { .. }))
    }

    /// A BINDING WITH NO RECORD THAT CANNOT BE READ REFUSES NO WRITE AND IS
    /// NEVER DISPATCHED ON. Two members pursue one item. The stored binding
    /// of the second has no record and its body is not JSON at all; the
    /// row's target key cell is as written, then empty, then of no known
    /// form. At each of the four sites the host's operator, a third member
    /// and the member that binding was made for each make a marked write
    /// that carries their name, on the item and on another item of the
    /// namespace: every write is made. The first pursuer's record, which
    /// reads, takes the mark of another's write; the unreadable binding
    /// gets no record, nothing is made up for it, and a turn start asked
    /// for it starts nothing, before the writes and after them.
    #[tokio::test]
    async fn attention_item_write_beside_a_binding_with_no_record_that_cannot_be_read_is_made() {
        use attention_dsl::AttentionWeighingRecord as Record;

        #[derive(Debug, Clone, Copy)]
        enum TargetKeyCell {
            AsWritten,
            Empty,
            OfNoKnownForm,
        }
        /// Two members pursue an item that waits for `gate`. The second
        /// pursuer's stored binding has no record and is not JSON at all.
        async fn beside_a_binding_that_cannot_be_read(
            gate: DateTime<Utc>,
            cell: TargetKeyCell,
        ) -> (
            Durable,
            WorkItem,
            WorkItem,
            WorkAttentionBinding,
            WorkAttentionBinding,
        ) {
            let scene = Durable::new(true);
            let (item, one) = scene
                .gated_goal("beside a binding that cannot be read", gate)
                .await;
            let other = scene.bind(&item, session_target()).await;
            let item = scene.item(&item).await;
            let (elsewhere, _) = scene
                .gated_goal("another item of the namespace", gate)
                .await;
            scene.remove_row(&other);
            damage_binding_beyond_json(&scene, &other);
            let cell = match cell {
                TargetKeyCell::AsWritten => None,
                TargetKeyCell::Empty => Some(None),
                TargetKeyCell::OfNoKnownForm => Some(Some("of no known form")),
            };
            if let Some(cell) = cell {
                let changed = scene
                    .raw()
                    .execute(
                        "UPDATE workgraph_attention SET target_key = ?1 WHERE binding_id = ?2",
                        rusqlite::params![cell, other.binding_id.as_str()],
                    )
                    .expect("the target key cell");
                assert_eq!(changed, 1);
            }
            (scene, item, elsewhere, one, other)
        }
        let gate = Utc::now() + Duration::hours(1);

        for cell in [
            TargetKeyCell::AsWritten,
            TargetKeyCell::Empty,
            TargetKeyCell::OfNoKnownForm,
        ] {
            for site in ITEM_WRITE_SITES {
                for writer in 0..3 {
                    let (scene, item, elsewhere, one, other) =
                        beside_a_binding_that_cannot_be_read(gate, cell).await;
                    let writer = match writer {
                        0 => operator(),
                        1 => another_member(),
                        _ => member_of(&other),
                    };
                    assert!(has_no_record(&scene, &other));
                    assert!(starts_nothing(&scene, &other, &item));
                    let counts = head_counts(&scene);

                    let written = write_item_through(
                        scene.store.as_ref(),
                        site,
                        &item,
                        gate,
                        written_by(writer.clone()),
                    )
                    .await;
                    assert!(
                        written.is_ok(),
                        "{cell:?} {site:?} {writer:?}: the write on the item: {written:?}"
                    );
                    let written = written.expect("the write");
                    assert_eq!(scene.item_read_again(&item).await, written);
                    assert_eq!(
                        scene.row(&one).expect("row").weighing.record,
                        Record::NeverWeighed,
                        "{cell:?} {site:?} {writer:?}: the record that reads takes the mark"
                    );

                    let other_write = write_item_through(
                        scene.store.as_ref(),
                        site,
                        &elsewhere,
                        gate,
                        written_by(writer.clone()),
                    )
                    .await;
                    assert!(
                        other_write.is_ok(),
                        "{cell:?} {site:?} {writer:?}: the write on another item: {other_write:?}"
                    );

                    assert!(
                        has_no_record(&scene, &other),
                        "{cell:?} {site:?} {writer:?}: nothing stands in for the record"
                    );
                    assert!(starts_nothing(&scene, &other, &written));
                    assert_eq!(head_counts(&scene), counts, "no count moved");
                }
            }
        }
    }

    /// THE ANSWERS OF A MARKED WRITE BECOME TYPED ERRORS OF THE WORKGRAPH
    /// ENUM. A service entry that makes a marked write answers
    /// `WorkGraphError`: the write's own error comes through as it is, a
    /// mark that could not be made as `AttentionMarkNotMade` with its
    /// binding and detail, and a commit call that failed as
    /// `CommitNotKnown`. Neither of the two is a store failure's text. The
    /// methods without the suffix carry no mark and keep answering a failed
    /// commit call as `Store`, as they always did.
    #[test]
    fn attention_marked_write_answers_become_typed_work_graph_errors() {
        let own: WorkGraphError = AttentionMarkedWriteError::Write(WorkGraphError::StaleRevision {
            id: crate::WorkItemId::generated(),
            expected: 1,
            actual: 2,
        })
        .into();
        assert!(
            matches!(
                own,
                WorkGraphError::StaleRevision {
                    expected: 1,
                    actual: 2,
                    ..
                }
            ),
            "{own:?}"
        );

        for binding_id in [Some("the binding".to_string()), None] {
            let not_made: WorkGraphError = AttentionMarkedWriteError::MarkNotMade {
                binding_id: binding_id.clone(),
                detail: "the record does not read".to_string(),
            }
            .into();
            assert!(
                matches!(
                    &not_made,
                    WorkGraphError::AttentionMarkNotMade { binding_id: named, detail }
                        if *named == binding_id && detail == "the record does not read"
                ),
                "{not_made:?}"
            );
        }

        let not_known: WorkGraphError = AttentionMarkedWriteError::CommitNotKnown {
            detail: "the commit call failed".to_string(),
        }
        .into();
        assert!(
            matches!(
                &not_known,
                WorkGraphError::CommitNotKnown { detail } if detail == "the commit call failed"
            ),
            "{not_known:?}"
        );

        let plain = AttentionMarkedWriteError::CommitNotKnown {
            detail: "the commit call failed".to_string(),
        }
        .into_write_error();
        assert!(
            matches!(&plain, WorkGraphError::Store(detail) if detail == "the commit call failed"),
            "{plain:?}"
        );
    }

    /// A TARGET WHOSE KEY CANNOT BE READ IS NEITHER THE WRITER NOR ANOTHER.
    /// The comparison of a binding's target with a named writer answers
    /// that it cannot say, and for an item write that is a mark that cannot
    /// be made, naming the binding: such a record is never taken as the
    /// writer's own, which would move it on a guess, nor as another's,
    /// which could mark a writer's own write.
    /// No stored binding can carry such a target (a session target's key
    /// is always readable and an owner target holds its key), so this is
    /// pinned at the comparison. The same comparison says that the host's
    /// operator is the writer when the target is a principal of the
    /// operator's name, and no other target.
    #[test]
    fn attention_binding_target_that_cannot_be_read_is_neither_the_writer_nor_another() {
        let unreadable = || -> Result<WorkOwnerKey, WorkGraphError> {
            Err(WorkGraphError::InvalidInput("no key".to_string()))
        };
        for writer in [operator(), another_member()] {
            assert_eq!(super::target_is_the_writer(unreadable(), &writer), None);
        }
        let not_told = super::whose_binding(None, "the binding");
        assert!(
            matches!(
                &not_told,
                Err(AttentionMarkedWriteError::MarkNotMade { binding_id: Some(binding_id), .. })
                    if binding_id == "the binding"
            ),
            "{not_told:?}"
        );
        assert!(matches!(
            super::whose_binding(Some(true), "the binding"),
            Ok(true)
        ));
        assert!(matches!(
            super::whose_binding(Some(false), "the binding"),
            Ok(false)
        ));

        let principal = |name: &str| WorkOwnerKey::principal(name).expect("owner key");
        assert_eq!(
            super::target_is_the_writer(Ok(principal("operator")), &operator()),
            Some(true)
        );
        assert_eq!(
            super::target_is_the_writer(Ok(principal("somebody else")), &operator()),
            Some(false)
        );
        assert_eq!(
            super::target_is_the_writer(
                Ok(WorkOwnerKey::agent("operator").expect("owner key")),
                &operator()
            ),
            Some(false),
            "a member named like the operator is not the operator"
        );
        let member = WorkOwnerKey::agent("another-writer").expect("owner key");
        assert_eq!(
            super::target_is_the_writer(Ok(member), &another_member()),
            Some(true)
        );
    }

    /// Make the engine refuse the next commit calls that move an item, by
    /// means the store's own connection allows and with nothing added to
    /// the store: the file gets a deferred foreign key that every update
    /// of an item violates, which the engine checks at the commit call and
    /// nowhere before it.
    fn refuse_commit_calls_that_move_an_item(scene: &Durable) {
        scene
            .raw()
            .execute_batch(
                "CREATE TABLE row_commit_parent (id INTEGER PRIMARY KEY);
                 CREATE TABLE row_commit_child (
                     parent INTEGER NOT NULL REFERENCES row_commit_parent (id)
                         DEFERRABLE INITIALLY DEFERRED);
                 CREATE TRIGGER row_commit_refused AFTER UPDATE ON workgraph_items
                 BEGIN
                     INSERT INTO row_commit_child (parent) VALUES (1);
                 END;",
            )
            .expect("the refusal of the commit call");
    }

    /// AT EACH OF THE FOUR SITES A MARKED WRITE THAT IS NOT MADE LEAVES
    /// NOTHING, AND A FAILED COMMIT CALL IS ANSWERED "NOT KNOWN". Through
    /// the update, the update with its bindings, the readiness observation
    /// and the claim: a record of the item that does not read answers
    /// `MarkNotMade` naming its binding; a ledger head that does not read
    /// answers `MarkNotMade` naming none; and a commit call the engine
    /// refuses answers `CommitNotKnown`. Each time a second store object
    /// reads the item whole as it stood before the write, and the ledger's
    /// rows are what they were.
    #[tokio::test]
    async fn attention_item_write_that_is_not_made_leaves_nothing_at_every_item_moving_site() {
        let gate = Utc::now() + Duration::hours(1);
        for site in ITEM_WRITE_SITES {
            // A record of the item that does not read.
            let scene = Durable::new(true);
            let (item, one) = scene.gated_goal("a mark that cannot be made", gate).await;
            let other = scene.bind(&item, session_target()).await;
            let item = scene.item(&item).await;
            let read_last = if one.binding_id.as_str() < other.binding_id.as_str() {
                &other
            } else {
                &one
            };
            let damaged = scene
                .raw()
                .execute(
                    "UPDATE workgraph_attention_weighing SET weighing_json = '{'
                      WHERE binding_id = ?1",
                    [read_last.binding_id.as_str()],
                )
                .expect("the record");
            assert_eq!(damaged, 1);
            let rows = scene.ledger_rows();
            let answer = write_item_through(
                scene.store.as_ref(),
                site,
                &item,
                gate,
                written_by(operator()),
            )
            .await;
            assert!(
                matches!(
                    &answer,
                    Err(AttentionMarkedWriteError::MarkNotMade { binding_id: Some(binding_id), .. })
                        if binding_id == read_last.binding_id.as_str()
                ),
                "{site:?}: {answer:?}"
            );
            assert_eq!(scene.item_read_again(&item).await, item, "{site:?}");
            assert_eq!(scene.ledger_rows(), rows, "{site:?}");

            // A ledger head that does not read.
            let scene = Durable::new(true);
            let (item, _) = scene.gated_goal("the head does not read", gate).await;
            scene
                .raw()
                .execute(
                    "UPDATE workgraph_attention_weighing_head SET epoch = 'not a number'",
                    [],
                )
                .expect("the head");
            let rows = scene.ledger_rows();
            let answer = write_item_through(
                scene.store.as_ref(),
                site,
                &item,
                gate,
                written_by(operator()),
            )
            .await;
            assert!(
                matches!(
                    answer,
                    Err(AttentionMarkedWriteError::MarkNotMade {
                        binding_id: None,
                        ..
                    })
                ),
                "{site:?}: {answer:?}"
            );
            assert_eq!(scene.item_read_again(&item).await, item, "{site:?}");
            assert_eq!(scene.ledger_rows(), rows, "{site:?}");

            // A commit call the engine refuses.
            let scene = Durable::new(true);
            let (item, binding) = scene.gated_goal("the commit call fails", gate).await;
            let item = scene.start_a_turn(&binding, &item).await;
            let rows = scene.ledger_rows();
            refuse_commit_calls_that_move_an_item(&scene);
            let answer = write_item_through(
                scene.store.as_ref(),
                site,
                &item,
                gate,
                written_by(operator()),
            )
            .await;
            assert!(
                matches!(
                    answer,
                    Err(AttentionMarkedWriteError::CommitNotKnown { .. })
                ),
                "{site:?}: {answer:?}"
            );
            assert_eq!(scene.item_read_again(&item).await, item, "{site:?}");
            assert_eq!(scene.ledger_rows(), rows, "{site:?}");
        }
    }

    /// A COMMIT CALL THAT FAILS IS ANSWERED "NOT KNOWN", A TYPE APART FROM A
    /// REFUSAL AND FROM A STORAGE FAILURE BEFORE THE COMMIT. The engine is
    /// made to refuse the commit call by means the store's own connection
    /// allows and with nothing added to the store: this row's file gets a
    /// deferred foreign key that every update of an item violates, which
    /// the engine checks at the commit call and nowhere before it. The
    /// write that carries a mark is answered `CommitNotKnown`; the plain
    /// method answers the store's error as it always did. The answer says
    /// that what became of the write is not known, and the item read again
    /// tells
    /// which: here the engine committed nothing, and a second store object
    /// reads the item whole at its revision under its old name and the
    /// record with no mark, so the write and its mark went the same way.
    /// With the refusal gone the same write is made and marked.
    #[tokio::test]
    async fn attention_item_write_whose_commit_call_fails_is_answered_not_known() {
        let scene = Durable::new(true);
        let gate = Utc::now() + Duration::hours(1);
        let (item, binding) = scene.goal("the commit call fails").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let rows = scene.ledger_rows();
        refuse_commit_calls_that_move_an_item(&scene);

        let answer = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(operator()),
        )
        .await;
        assert!(
            matches!(
                answer,
                Err(AttentionMarkedWriteError::CommitNotKnown { .. })
            ),
            "{answer:?}"
        );
        let (next, event) = renamed(&item);
        let plain = scene
            .store
            .update_item_cas(next, item.revision, event)
            .await;
        assert!(
            matches!(plain, Err(WorkGraphError::Store(_))),
            "the plain method answers the store's error: {plain:?}"
        );

        // The item read again tells which.
        assert_eq!(scene.item_read_again(&item).await, item);
        assert_eq!(
            scene.ledger_rows(),
            rows,
            "the mark went the way of the write"
        );

        scene
            .raw()
            .execute_batch("DROP TRIGGER row_commit_refused;")
            .expect("the refusal is gone");
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the write");
        let row = scene.row(&binding).expect("row");
        assert_eq!(row.weighing.marked_item_revision, written.revision);
        assert_eq!(row.marked_by, Some(operator()));
        assert_eq!(scene.item_read_again(&item).await, written);
    }

    /// EVERY NAMED WRITER IS ANOTHER FOR EVERY RECORD BUT ITS OWN, A PURSUER
    /// OF THE ITEM INCLUDED. Two members pursue one item and both records
    /// stand at its revision. One of them writes through a method that
    /// carries its name: the writer's own record is moved to the written
    /// revision inside the write, and the other pursuer's record is not
    /// moved: it takes the mark of another's write, and exactly one turn is
    /// owed for it. The other
    /// pursuer's own write then leaves its own record as stored, since that
    /// record owes a turn, and marks the first one's. A pursuer's write
    /// while another pursuer's turn is started is marked on that started
    /// record, with the writer's name. A writer whose binding is paused,
    /// has no record, was superseded or was stopped is another for the
    /// other's record all the same, and so is the host's operator when it
    /// pursues the item.
    #[tokio::test]
    async fn attention_item_write_by_a_pursuer_marks_every_record_but_its_own() {
        use attention_dsl::AttentionWeighingRecord as Record;

        fn member(binding: &WorkAttentionBinding) -> AttentionWriter {
            AttentionWriter::Member(binding.target.owner_key().expect("target key"))
        }
        /// Two members that pursue one item, both records baselined at the
        /// item's revision.
        async fn two_pursuers(
            title: &str,
        ) -> (
            Durable,
            WorkItem,
            WorkAttentionBinding,
            WorkAttentionBinding,
        ) {
            let scene = Durable::new(true);
            let (item, one) = scene.goal(title).await;
            let other = scene.bind(&item, session_target()).await;
            let item = scene.item(&item).await;
            for binding in [&one, &other] {
                assert_eq!(
                    scene.row(binding).expect("row").weighing,
                    baselined_at(item.revision)
                );
            }
            (scene, item, one, other)
        }
        let gate = Utc::now() + Duration::hours(1);

        // One pursuer writes: its own record is moved with the write, and
        // the other's is marked and not moved.
        let (scene, item, one, other) = two_pursuers("two pursuers").await;
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member(&one)),
        )
        .await
        .expect("a pursuer's write is made");
        assert_eq!(written.revision, item.revision + 1);
        assert_eq!(
            scene.row(&one).expect("row").weighing,
            baselined_at(written.revision),
            "the writer's own record is moved with its write"
        );
        let others = scene.row(&other).expect("row");
        assert_eq!(
            others.weighing.record,
            Record::NeverWeighed,
            "another pursuer's record takes the mark of the write"
        );
        assert_eq!(others.weighing.weighed_item_revision, 0);

        // The other pursuer writes in its turn's stead: its own record owed
        // a turn and is left as stored, and the first one's is marked.
        let others = stored_ledger_row(&scene, &other);
        let again = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &written,
            gate,
            written_by(member(&other)),
        )
        .await
        .expect("the other pursuer's write is made");
        assert_eq!(
            stored_ledger_row(&scene, &other),
            others,
            "a record that owed a turn is not moved by its writer's own write"
        );
        assert_eq!(
            scene.row(&one).expect("row").weighing.record,
            Record::NeverWeighed,
            "and the first pursuer's record is marked in its turn"
        );
        // Exactly one turn is owed for each: it starts, and once it has
        // completed with nothing written, nothing is owed.
        for binding in [&one, &other] {
            assert_eq!(
                scene.decide(binding, &again, 0),
                AttentionTurnStartDecision::Started { starts: 1 }
            );
            scene
                .complete(binding, again.revision, 0)
                .expect("the completion");
            assert_eq!(
                scene.decide(binding, &again, 1),
                AttentionTurnStartDecision::UpToDate
            );
        }

        // A pursuer's write while another pursuer's turn is started is
        // marked on that started record, with the writer's name.
        let (scene, item, one, other) = two_pursuers("the other pursuer's turn is started").await;
        let item = scene.start_a_turn(&other, &item).await;
        let started = scene.row(&other).expect("row");
        assert_eq!(started.weighing.record, Record::Started);
        assert_eq!(started.weighing.marked_item_revision, 0);
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member(&one)),
        )
        .await
        .expect("a pursuer's write during another pursuer's turn");
        let marked = scene.row(&other).expect("row");
        assert_eq!(marked.weighing.record, Record::Started);
        assert_eq!(marked.weighing.marked_item_revision, written.revision);
        assert_eq!(marked.marked_by, Some(member(&one)));
        assert_eq!(marked.weighing.starts, started.weighing.starts);

        // A member whose binding is paused is another for the other's
        // record, and its own record is moved while it is paused.
        let (scene, item, one, other) = two_pursuers("one pursuer paused").await;
        let paused = pause(&scene, &other).await;
        let item = scene.item(&item).await;
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member(&paused)),
        )
        .await
        .expect("the paused pursuer's write is made");
        assert_eq!(written.revision, item.revision + 1);
        assert_eq!(
            scene.row(&one).expect("row").weighing.record,
            Record::NeverWeighed,
            "the write of a member with a paused binding is another's for the other pursuer"
        );
        assert_eq!(
            scene.row(&paused).expect("row").weighing,
            baselined_at(written.revision),
            "a paused binding's own record is moved by its target's write"
        );

        // So is a member whose binding has no record: nothing is made for
        // its own binding, and the other's record is marked.
        let (scene, item, one, other) = two_pursuers("one pursuer has no record").await;
        scene.remove_row(&other);
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member(&other)),
        )
        .await
        .expect("the write of a pursuer with no record is made");
        assert_eq!(written.revision, item.revision + 1);
        assert_eq!(scene.row(&other), None, "no record is made for the writer");
        assert_eq!(
            scene.row(&one).expect("row").weighing.record,
            Record::NeverWeighed
        );

        // A member whose binding was superseded: its write is another's for
        // the pursuer that remains, whose record stands baselined between
        // the reassign and the write.
        let (scene, item, one, other) = two_pursuers("one pursuer superseded").await;
        let (superseded, _) = scene.reassign(&other, session_target()).await;
        assert!(superseded.status.is_terminal());
        let item = scene.item(&item).await;
        assert_eq!(
            scene.row(&one).expect("row").weighing,
            baselined_at(item.revision),
            "the remaining pursuer's record before the write"
        );
        write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member(&superseded)),
        )
        .await
        .expect("the write of a member that pursued");
        assert_eq!(
            scene.row(&one).expect("row").weighing.record,
            Record::NeverWeighed,
            "its write is another's for the pursuer that remains"
        );

        // And a member whose binding was stopped.
        let (scene, item, one, other) = two_pursuers("one pursuer stopped").await;
        let now = Utc::now();
        let stopped = WorkAttentionMachine::stop(other.clone(), other.machine_state.revision, now)
            .expect("the stop");
        let event = crate::store::attention_transition_event(&stopped, now);
        let stopped = scene
            .store
            .update_attention_cas(stopped, other.machine_state.revision, event)
            .await
            .expect("the stopped binding");
        assert_eq!(stopped.status, WorkAttentionStatus::Stopped);
        let item = scene.item(&item).await;
        assert_eq!(
            scene.row(&one).expect("row").weighing,
            baselined_at(item.revision),
            "the remaining pursuer's record before the write"
        );
        write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member(&stopped)),
        )
        .await
        .expect("the write of a member whose binding was stopped");
        assert_eq!(
            scene.row(&one).expect("row").weighing.record,
            Record::NeverWeighed,
            "its write is another's for the pursuer that remains"
        );

        // The host's operator that pursues the item is a named writer like
        // a member: its own record is moved and the member's is marked.
        let scene = Durable::new(true);
        let (item, one) = scene.goal("pursued by the operator as well").await;
        let operators = scene
            .bind(
                &item,
                GoalAttentionTarget::Owner {
                    owner_key: WorkOwnerKey::principal("operator").expect("owner key"),
                },
            )
            .await;
        let item = scene.item(&item).await;
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the operator's write is made");
        assert_eq!(
            scene.row(&one).expect("row").weighing.record,
            Record::NeverWeighed,
            "the operator's write is another's for the member that pursues the item"
        );
        assert_eq!(
            scene.row(&operators).expect("row").weighing,
            baselined_at(written.revision),
            "and the operator's own record is moved with its write"
        );
    }

    /// A HOLDER OF ANOTHER MODE AND A PURSUER ARE ANOTHER FOR EACH OTHER, AND
    /// NO WRITE MARKS ITS WRITER'S OWN RECORD. A named writer that holds a
    /// binding of the item in another mode, Review or Judge, is another
    /// writer for the pursuer: at each of the four sites its write is made
    /// and marks the pursuer's record, in the write's own transaction, and
    /// its own record is moved to the written revision with no mark, so a
    /// turn start offered for its own binding owes nothing. A started record
    /// of the holder stays started where it was, with the written revision
    /// recorded beside it for its turn's completion. The
    /// pursuer's write moves the pursuer's own record and marks the
    /// holder's. A third member's write, the operator's, and a write that
    /// names nobody mark every record, the holder's too. A writer that holds
    /// a Pursue binding and a Review binding of the item has both of its own
    /// records moved, the paused one too, and marks every other record.
    #[tokio::test]
    async fn attention_item_write_by_a_holder_of_another_mode_marks_the_pursuers() {
        use attention_dsl::AttentionWeighingRecord as Record;

        fn member(binding: &WorkAttentionBinding) -> AttentionWriter {
            AttentionWriter::Member(binding.target.owner_key().expect("target key"))
        }
        async fn bind_as(
            scene: &Durable,
            item: &WorkItem,
            target: GoalAttentionTarget,
            mode: WorkAttentionMode,
        ) -> WorkAttentionBinding {
            let current = scene.item(item).await;
            scene
                .service
                .bind_goal_attention(GoalBindExistingRequest {
                    item_id: current.id.clone(),
                    expected_item_revision: current.revision,
                    realm_id: None,
                    namespace: None,
                    target,
                    mode,
                    delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                    projection_policy: AttentionProjectionPolicy::default(),
                })
                .await
                .expect("bind")
                .attention
        }

        /// One member pursues an item that waits for `gate` and another
        /// holds a binding of it in `mode`; both records are baselined at
        /// the item's revision.
        async fn pursued_and_attended(
            mode: WorkAttentionMode,
            gate: DateTime<Utc>,
        ) -> (
            Durable,
            WorkItem,
            WorkAttentionBinding,
            WorkAttentionBinding,
        ) {
            let scene = Durable::new(true);
            let (item, pursuer) = scene
                .gated_goal("pursued by one, attended by another", gate)
                .await;
            let holder = bind_as(&scene, &item, session_target(), mode).await;
            assert_eq!(holder.mode, mode);
            let item = scene.item(&item).await;
            for binding in [&pursuer, &holder] {
                assert_eq!(
                    scene.row(binding).expect("row").weighing,
                    baselined_at(item.revision)
                );
            }
            (scene, item, pursuer, holder)
        }
        /// The binding's ledger row as it is stored.
        fn stored(scene: &Durable, binding: &WorkAttentionBinding) -> Option<StoredLedgerRow> {
            scene
                .ledger_rows()
                .into_iter()
                .find(|row| row.0 == binding.binding_id.as_str())
        }
        let gate = Utc::now() + Duration::hours(1);

        for mode in [WorkAttentionMode::Review, WorkAttentionMode::Judge] {
            // The holder of that mode writes, at each site: the pursuer's
            // record is marked, and the holder's own record is moved to
            // the written revision with no mark.
            for site in ITEM_WRITE_SITES {
                let (scene, item, pursuer, holder) = pursued_and_attended(mode, gate).await;
                let own = scene.row(&holder).expect("row");
                let written = write_item_through(
                    scene.store.as_ref(),
                    site,
                    &item,
                    gate,
                    written_by(member(&holder)),
                )
                .await;
                assert!(written.is_ok(), "{mode:?} {site:?}: the write: {written:?}");
                let written = written.expect("the write");
                assert_eq!(written.revision, item.revision + 1);
                assert_eq!(
                    scene.row(&pursuer).expect("row").weighing.record,
                    Record::NeverWeighed,
                    "{mode:?} {site:?}: the write of a holder of that mode is another's for the pursuer"
                );
                let moved = scene.row(&holder).expect("row");
                assert_eq!(
                    moved.weighing,
                    baselined_at(written.revision),
                    "{mode:?} {site:?}: the writer's own record is moved with its write"
                );
                assert_eq!(moved.row_revision, own.row_revision + 1);
                assert_eq!(
                    moved.marked_by, None,
                    "{mode:?} {site:?}: the write marks no record of its own writer"
                );
            }

            // The holder's own write owes it no turn: the record stands at
            // the written revision when the write is answered. The same
            // write with no mark moves
            // nothing: the record then stands behind the item and a turn is
            // owed, since nothing says whose write it was.
            let (scene, item, _, holder) = pursued_and_attended(mode, gate).await;
            assert_eq!(
                scene.decide(&holder, &item, 0),
                AttentionTurnStartDecision::UpToDate,
                "{mode:?}: the holder's record before its write"
            );
            let written = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                written_by(member(&holder)),
            )
            .await
            .expect("the write");
            assert_eq!(
                scene.row(&holder).expect("row").weighing,
                baselined_at(written.revision)
            );
            assert_eq!(
                scene.decide(&holder, &written, 0),
                AttentionTurnStartDecision::UpToDate,
                "{mode:?}: the holder's own write owes it no turn"
            );
            let (scene, item, _, holder) = pursued_and_attended(mode, gate).await;
            let written = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                AttentionItemWriteMark::none(),
            )
            .await
            .expect("the write that carries no mark");
            assert_eq!(
                scene.row(&holder).expect("row").weighing,
                baselined_at(item.revision)
            );
            assert_eq!(
                scene.decide(&holder, &written, 0),
                AttentionTurnStartDecision::Started { starts: 1 },
                "{mode:?}: a write that carries no mark moves nothing, and a turn is owed"
            );

            // The holder's own started record is never marked by its write
            // and stays started where it was: the store records the written
            // revision beside it, for the completion of that turn.
            let (scene, item, pursuer, holder) = pursued_and_attended(mode, gate).await;
            let item = scene.start_a_turn(&holder, &item).await;
            let own = scene.row(&holder).expect("row");
            assert_eq!(own.weighing.record, Record::Started);
            let written = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                written_by(member(&holder)),
            )
            .await
            .expect("the write of a holder whose turn runs");
            let after = scene.row(&holder).expect("row");
            assert_eq!(
                after.weighing,
                AttentionWeighing {
                    own_writes_through_item_revision: written.revision,
                    ..own.weighing
                },
                "{mode:?}: a started record of the writer"
            );
            assert_eq!(after.marked_by, None, "{mode:?}");
            assert_eq!(
                scene.row(&pursuer).expect("row").weighing.record,
                Record::NeverWeighed,
                "{mode:?}: the pursuer's record beside it"
            );

            // A record that does not read is a mark that cannot be made, the
            // writer's own included: what it holds cannot be said, so it is
            // not decided that nothing is owed to it. The holder's write and
            // a third member's are both refused naming the binding, and
            // nothing of either is committed.
            let (scene, item, _, holder) = pursued_and_attended(mode, gate).await;
            let damaged = scene
                .raw()
                .execute(
                    "UPDATE workgraph_attention_weighing SET weighing_json = '{'
                      WHERE binding_id = ?1",
                    rusqlite::params![holder.binding_id.as_str()],
                )
                .expect("the record");
            assert_eq!(damaged, 1);
            let rows = scene.ledger_rows();
            for writer in [member(&holder), another_member()] {
                let not_made = write_item_through(
                    scene.store.as_ref(),
                    ItemWriteSite::Update,
                    &item,
                    gate,
                    written_by(writer),
                )
                .await;
                assert!(
                    matches!(
                        &not_made,
                        Err(AttentionMarkedWriteError::MarkNotMade { binding_id: Some(binding_id), .. })
                            if binding_id == holder.binding_id.as_str()
                    ),
                    "{mode:?}: {not_made:?}"
                );
                assert_eq!(scene.item_read_again(&item).await, item);
                assert_eq!(scene.ledger_rows(), rows);
            }

            // The pursuer writes: its own record is moved, and the holder's
            // is marked, since the pursuer is another for it.
            let (scene, item, pursuer, holder) = pursued_and_attended(mode, gate).await;
            let written = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                written_by(member(&pursuer)),
            )
            .await
            .expect("the pursuer's write");
            assert_eq!(
                scene.row(&holder).expect("row").weighing.record,
                Record::NeverWeighed,
                "{mode:?}: a pursuer's write is another's for the holder of that mode"
            );
            assert_eq!(
                scene.row(&pursuer).expect("row").weighing,
                baselined_at(written.revision),
                "{mode:?}: the pursuer's own record is moved with its write"
            );

            // A third member writes: every record is marked, the holder's
            // too.
            let (scene, item, pursuer, holder) = pursued_and_attended(mode, gate).await;
            write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                written_by(another_member()),
            )
            .await
            .expect("a third member's write");
            for binding in [&pursuer, &holder] {
                assert_eq!(
                    scene.row(binding).expect("row").weighing.record,
                    Record::NeverWeighed,
                    "{mode:?}: a third member's write marks every record"
                );
            }

            // The operator's write marks every record as well, and a write
            // that names nobody leaves no record out for a writer.
            let (scene, item, pursuer, holder) = pursued_and_attended(mode, gate).await;
            write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                written_by(operator()),
            )
            .await
            .expect("the operator's write");
            for binding in [&pursuer, &holder] {
                assert_eq!(
                    scene.row(binding).expect("row").weighing.record,
                    Record::NeverWeighed,
                    "{mode:?}: the operator's write marks every record"
                );
            }
            let (scene, item, pursuer, holder) = pursued_and_attended(mode, gate).await;
            write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                written_by_nobody_named(),
            )
            .await
            .expect("a write that names nobody");
            for binding in [&pursuer, &holder] {
                assert_eq!(
                    scene.row(binding).expect("row").weighing.record,
                    Record::NeverWeighed,
                    "{mode:?}: a write that names nobody marks every record"
                );
            }
        }

        // One writer holds a Pursue binding, paused, and a Review binding of
        // the item: both of its own records are moved, and the goal's
        // pursuer's record is marked.
        let scene = Durable::new(true);
        let (item, goals) = scene.goal("pursued and reviewed by one member").await;
        let target = session_target();
        let pursuing = bind_as(&scene, &item, target.clone(), WorkAttentionMode::Pursue).await;
        let paused = pause(&scene, &pursuing).await;
        assert!(!paused.status.is_terminal());
        let reviewing = bind_as(&scene, &item, target, WorkAttentionMode::Review).await;
        assert_eq!(reviewing.mode, WorkAttentionMode::Review);
        let item = scene.item(&item).await;
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member(&reviewing)),
        )
        .await
        .expect("the write");
        assert_eq!(written.revision, item.revision + 1);
        assert_eq!(
            scene.row(&goals).expect("row").weighing.record,
            Record::NeverWeighed,
            "the writer is another for the goal's own pursuer"
        );
        for own in [&paused, &reviewing] {
            assert_eq!(
                scene.row(own).expect("row").weighing,
                baselined_at(written.revision),
                "each record of the writer's own is moved with its write"
            );
        }
    }

    /// THE MEMORY STORE MARKS AN ITEM WRITE UNDER THE LOCK THE WRITE HOLDS.
    /// The same rules as the durable store's, over the same machine: at
    /// every site the operator's write is marked at its revision beside
    /// the operator's name while a start is outstanding; a write that
    /// carries no mark marks nothing; and a store that holds no witness
    /// marks nothing. Every named writer is another for every record but its
    /// own: a pursuer's write marks the other pursuer's record and the
    /// record of a holder of another mode; the holder of a Review or a
    /// Judge binding marks the pursuer's record and has its own moved, at
    /// every site; a third member marks both.
    #[tokio::test]
    async fn attention_item_write_in_the_memory_store_follows_the_same_rules() {
        use attention_dsl::AttentionWeighingRecord as Record;

        async fn stored_row(scene: &Scene) -> AttentionLedgerRow {
            let key = super::attention_key(
                &scene.item.realm_id,
                &scene.item.namespace,
                &scene.binding.binding_id,
            );
            scene
                .store
                .inner
                .read()
                .await
                .attention_weighing
                .get(&key)
                .cloned()
                .expect("row")
        }

        let gate = Utc::now() + Duration::hours(1);
        for site in ITEM_WRITE_SITES {
            let scene = Scene::new("marked under the write's lock").await;
            let now = Utc::now();
            scene.mark_at(now).await;
            assert_eq!(
                scene.decide_at(scene.item.revision, 0, now).await,
                AttentionTurnStartDecision::Started { starts: 1 }
            );
            let started = stored_row(&scene).await;
            let mut item = scene.item.clone();
            if site == ItemWriteSite::Readiness {
                // The item waits for the gate from here on.
                item = scene
                    .service
                    .update(UpdateWorkItemRequest {
                        id: item.id.clone(),
                        realm_id: None,
                        namespace: None,
                        expected_revision: item.revision,
                        title: None,
                        description: None,
                        priority: None,
                        completion_policy: None,
                        labels: None,
                        due_at: None,
                        not_before: Some(gate),
                        snoozed_until: None,
                        finish_by: None,
                        external_refs: Vec::new(),
                    })
                    .await
                    .expect("the gate");
            }
            assert_eq!(
                stored_row(&scene).await,
                started,
                "{site:?}: a write that carries no mark marks nothing"
            );

            let written = write_item_through(
                scene.store.as_ref(),
                site,
                &item,
                gate,
                written_by(operator()),
            )
            .await;
            assert!(written.is_ok(), "{site:?}: the write: {written:?}");
            let written = written.expect("the write");
            let row = stored_row(&scene).await;
            assert_eq!(
                row.weighing,
                AttentionWeighing {
                    marked_item_revision: written.revision,
                    ..started.weighing
                },
                "{site:?}: the mark stands at the revision the write made"
            );
            assert_eq!(row.weighing.record, Record::Started);
            assert_eq!(
                row.marked_by,
                Some(operator()),
                "{site:?}: beside its writer"
            );
        }

        // A member's write marks no record of its own. This record stood
        // behind the item before the write (the scene's claim moved the
        // item), so it is not moved either: it is as it was after the
        // target's own write, and is marked by the next write of another.
        let scene = Scene::new("written by its own pursuer").await;
        let before = stored_row(&scene).await;
        assert_eq!(before.weighing.record, Record::Baselined);
        assert!(before.weighing.weighed_item_revision < scene.item.revision);
        let own = AttentionWriter::Member(scene.binding.target.owner_key().expect("target key"));
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &scene.item,
            gate,
            written_by(own),
        )
        .await
        .expect("the pursuer's write is made");
        assert_eq!(written.revision, scene.item.revision + 1);
        assert_eq!(stored_row(&scene).await, before);
        write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &written,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the operator's write");
        assert_eq!(
            stored_row(&scene).await.weighing.record,
            Record::NeverWeighed
        );

        // Two members pursue one item. One writes with its name: the other's
        // record is marked, since every named writer is another for every
        // record but its own. The other's binding is then paused and that
        // member writes: its own record owes a turn and is left as it is,
        // and the first one's is marked in its turn.
        let scene = Scene::new("two pursuers in the memory store").await;
        let second = scene
            .service
            .bind_goal_attention(GoalBindExistingRequest {
                item_id: scene.item.id.clone(),
                expected_item_revision: scene.item.revision,
                realm_id: None,
                namespace: None,
                target: session_target(),
                mode: WorkAttentionMode::Pursue,
                delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                projection_policy: AttentionProjectionPolicy::default(),
            })
            .await
            .expect("bind")
            .attention;
        let row_of = |store: Arc<MemoryWorkGraphStore>, binding: WorkAttentionBinding| async move {
            let key = super::attention_key(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
            );
            let state = store.inner.read().await;
            state.attention_weighing.get(&key).cloned().expect("row")
        };
        let firsts = stored_row(&scene).await;
        assert_eq!(
            row_of(scene.store.clone(), second.clone())
                .await
                .weighing
                .record,
            Record::Baselined
        );
        let own = AttentionWriter::Member(scene.binding.target.owner_key().expect("target key"));
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &scene.item,
            gate,
            written_by(own),
        )
        .await
        .expect("a pursuer's write is made");
        assert_eq!(
            row_of(scene.store.clone(), second.clone())
                .await
                .weighing
                .record,
            Record::NeverWeighed,
            "a pursuer's write is another's for the other pursuer's record"
        );
        assert_eq!(
            stored_row(&scene).await,
            firsts,
            "the writer's own record, which stood behind, is as it was"
        );
        let paused = scene
            .service
            .pause_attention(AttentionPauseRequest {
                binding_id: second.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: second.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause");
        let _ = paused;
        let seconds = row_of(scene.store.clone(), second.clone()).await;
        let pausing = AttentionWriter::Member(second.target.owner_key().expect("target key"));
        write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &written,
            gate,
            written_by(pausing),
        )
        .await
        .expect("the paused pursuer's write is made");
        assert_eq!(
            row_of(scene.store.clone(), second.clone()).await,
            seconds,
            "a record that owed a turn is not moved by its writer's own write"
        );
        assert_eq!(
            stored_row(&scene).await.weighing.record,
            Record::NeverWeighed,
            "the write of a member with a paused binding is another's for the first pursuer"
        );

        // A holder of another mode and a pursuer are another for each other,
        // in this store too: the write of a holder of a Review binding only,
        // and of a Judge binding only, marks the pursuer's record, and so
        // does the write of a holder of a paused Pursue binding and a Review
        // binding.
        async fn bind_in_memory(
            scene: &Scene,
            target: GoalAttentionTarget,
            mode: WorkAttentionMode,
        ) -> WorkAttentionBinding {
            scene
                .service
                .bind_goal_attention(GoalBindExistingRequest {
                    item_id: scene.item.id.clone(),
                    expected_item_revision: scene.item.revision,
                    realm_id: None,
                    namespace: None,
                    target,
                    mode,
                    delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                    projection_policy: AttentionProjectionPolicy::default(),
                })
                .await
                .expect("bind")
                .attention
        }
        async fn stored_row_of(
            scene: &Scene,
            binding: &WorkAttentionBinding,
        ) -> AttentionLedgerRow {
            let key = super::attention_key(
                &scene.item.realm_id,
                &scene.item.namespace,
                &binding.binding_id,
            );
            scene
                .store
                .inner
                .read()
                .await
                .attention_weighing
                .get(&key)
                .cloned()
                .expect("row")
        }
        // No write marks its writer's own record, in this store too. The
        // holder of a Review binding only, and of a Judge binding only,
        // writes: the pursuer's record is marked and the holder's own is as
        // it was. The pursuer writes: no record is marked. A third member
        // writes: every record is marked, the holder's too.
        for mode in [WorkAttentionMode::Review, WorkAttentionMode::Judge] {
            for site in ITEM_WRITE_SITES {
                let mut scene = Scene::new("attended in another mode").await;
                if site == ItemWriteSite::Readiness {
                    // The item waits for the gate from here on, before the
                    // holder is bound: the write carries no mark.
                    scene.item = scene
                        .service
                        .update(UpdateWorkItemRequest {
                            id: scene.item.id.clone(),
                            realm_id: None,
                            namespace: None,
                            expected_revision: scene.item.revision,
                            title: None,
                            description: None,
                            priority: None,
                            completion_policy: None,
                            labels: None,
                            due_at: None,
                            not_before: Some(gate),
                            snoozed_until: None,
                            finish_by: None,
                            external_refs: Vec::new(),
                        })
                        .await
                        .expect("the gate");
                }
                let other = bind_in_memory(&scene, session_target(), mode).await;
                assert_eq!(stored_row(&scene).await.weighing.record, Record::Baselined);
                let own = stored_row_of(&scene, &other).await;
                assert_eq!(own.weighing, baselined_at(scene.item.revision));
                let holder = AttentionWriter::Member(other.target.owner_key().expect("target key"));
                let written = write_item_through(
                    scene.store.as_ref(),
                    site,
                    &scene.item,
                    gate,
                    written_by(holder),
                )
                .await;
                assert!(written.is_ok(), "{mode:?} {site:?}: the write: {written:?}");
                let written = written.expect("the write");
                assert_eq!(
                    stored_row(&scene).await.weighing.record,
                    Record::NeverWeighed,
                    "{mode:?} {site:?}: the write of a holder of that mode is another's for the pursuer"
                );
                let moved = stored_row_of(&scene, &other).await;
                assert_eq!(
                    moved.weighing,
                    baselined_at(written.revision),
                    "{mode:?} {site:?}: the writer's own record is moved with its write"
                );
                assert_eq!(
                    moved.marked_by, None,
                    "{mode:?} {site:?}: the write marks no record of its own writer"
                );
            }

            let scene = Scene::new("attended in another mode, written by the pursuer").await;
            let other = bind_in_memory(&scene, session_target(), mode).await;
            let pursuers = stored_row(&scene).await;
            let pursuer =
                AttentionWriter::Member(scene.binding.target.owner_key().expect("target key"));
            write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &scene.item,
                gate,
                written_by(pursuer),
            )
            .await
            .expect("the pursuer's write");
            assert_eq!(
                stored_row_of(&scene, &other).await.weighing.record,
                Record::NeverWeighed,
                "{mode:?}: a pursuer's write is another's for the holder of that mode"
            );
            assert_eq!(
                stored_row(&scene).await,
                pursuers,
                "{mode:?}: the pursuer's own record, which stood behind, is as it was"
            );

            let scene = Scene::new("attended in another mode, written by a third").await;
            let other = bind_in_memory(&scene, session_target(), mode).await;
            write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &scene.item,
                gate,
                written_by(another_member()),
            )
            .await
            .expect("a third member's write");
            assert_eq!(
                stored_row(&scene).await.weighing.record,
                Record::NeverWeighed,
                "{mode:?}: a third member's write marks the pursuer's record"
            );
            assert_eq!(
                stored_row_of(&scene, &other).await.weighing.record,
                Record::NeverWeighed,
                "{mode:?}: a third member's write marks the holder's record too"
            );
        }
        let scene = Scene::new("pursued and reviewed by one member").await;
        let target = session_target();
        let pursuing = bind_in_memory(&scene, target.clone(), WorkAttentionMode::Pursue).await;
        scene
            .service
            .pause_attention(AttentionPauseRequest {
                binding_id: pursuing.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: pursuing.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause");
        let reviewing = bind_in_memory(&scene, target, WorkAttentionMode::Review).await;
        let holder = AttentionWriter::Member(reviewing.target.owner_key().expect("target key"));
        write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &scene.item,
            gate,
            written_by(holder),
        )
        .await
        .expect("the write");
        assert_eq!(
            stored_row(&scene).await.weighing.record,
            Record::NeverWeighed,
            "the holder of a paused Pursue binding is another for the goal's own pursuer"
        );

        // A member whose binding was stopped, and one whose binding was
        // superseded, are another for the pursuer that remains in this
        // store as well: the write of each marks its record.
        for superseded in [false, true] {
            let scene = Scene::new("a pursuer whose binding ended").await;
            let ended = bind_in_memory(&scene, session_target(), WorkAttentionMode::Pursue).await;
            let holder = AttentionWriter::Member(ended.target.owner_key().expect("target key"));
            if superseded {
                let reassigned = scene
                    .service
                    .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                        binding_id: ended.binding_id.clone(),
                        realm_id: None,
                        namespace: None,
                        expected_revision: ended.machine_state.revision,
                        target: session_target(),
                        principal: "operator".to_string(),
                        reason: "the row replaces the binding".to_string(),
                    })
                    .await
                    .expect("reassign");
                assert_eq!(reassigned.previous.status, WorkAttentionStatus::Superseded);
            } else {
                let now = Utc::now();
                let stopped =
                    WorkAttentionMachine::stop(ended.clone(), ended.machine_state.revision, now)
                        .expect("the stop");
                let event = crate::store::attention_transition_event(&stopped, now);
                let stopped = scene
                    .store
                    .update_attention_cas(stopped, ended.machine_state.revision, event)
                    .await
                    .expect("the stopped binding");
                assert_eq!(stopped.status, WorkAttentionStatus::Stopped);
            }
            assert_eq!(
                stored_row(&scene).await.weighing.record,
                Record::Baselined,
                "the remaining pursuer's record before the write"
            );
            write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &scene.item,
                gate,
                written_by(holder),
            )
            .await
            .expect("the write of a member that pursued");
            assert_eq!(
                stored_row(&scene).await.weighing.record,
                Record::NeverWeighed,
                "superseded {superseded}: its write is another's for the pursuer that remains"
            );
        }

        // A store that holds no witness: its ledger is closed, and no item
        // write through it is marked.
        let store = Arc::new(MemoryWorkGraphStore::new());
        assert!(matches!(
            store.ensure_attention_weighing_ledger().await,
            AttentionLedgerCreation::CreatedClosed { .. }
        ));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let goal = service
            .create_goal(goal_request(
                "no witness",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await
            .expect("create goal");
        let key = super::attention_key(
            &goal.item.realm_id,
            &goal.item.namespace,
            &goal.attention.binding_id,
        );
        let before = store
            .inner
            .read()
            .await
            .attention_weighing
            .get(&key)
            .cloned();
        assert!(before.is_some(), "the binding has its first record");
        let written = write_item_through(
            store.as_ref(),
            ItemWriteSite::Update,
            &goal.item,
            gate,
            written_by(operator()),
        )
        .await
        .expect("the write stands");
        assert_eq!(written.revision, goal.item.revision + 1);
        assert_eq!(
            store
                .inner
                .read()
                .await
                .attention_weighing
                .get(&key)
                .cloned(),
            before,
            "a store with no witness marks nothing"
        );
    }

    /// The item as an earlier build left it: its machine state carries a
    /// blocker count that the graph no longer gives. No write of this build
    /// leaves one (an item is created with none, and a refresh is written
    /// only with a claim or an observation, which need none), so the row
    /// puts it into the stored item. The next claim or readiness
    /// observation then refreshes the item before its own step: two
    /// revisions in one call.
    fn leave_a_stale_blocker_count(scene: &Durable, item: &WorkItem) {
        let conn = scene.raw();
        let stored: String = conn
            .query_row(
                "SELECT item_json FROM workgraph_items WHERE item_id = ?1",
                rusqlite::params![item.id.as_str()],
                |row| row.get(0),
            )
            .expect("the stored item");
        let mut value: serde_json::Value = serde_json::from_str(&stored).expect("json");
        let replaced = value
            .get_mut("machine_state")
            .and_then(serde_json::Value::as_object_mut)
            .expect("the item's machine state")
            .insert("unresolved_blocker_count".to_string(), serde_json::json!(1));
        assert!(replaced.is_some(), "the machine state has a blocker count");
        let changed = conn
            .execute(
                "UPDATE workgraph_items SET item_json = ?1 WHERE item_id = ?2",
                rusqlite::params![value.to_string(), item.id.as_str()],
            )
            .expect("the item");
        assert_eq!(changed, 1);
    }

    /// The binding's ledger row as it is stored.
    fn stored_ledger_row(
        scene: &Durable,
        binding: &WorkAttentionBinding,
    ) -> Option<StoredLedgerRow> {
        scene
            .ledger_rows()
            .into_iter()
            .find(|row| row.0 == binding.binding_id.as_str())
    }

    fn member_of(binding: &WorkAttentionBinding) -> AttentionWriter {
        AttentionWriter::Member(binding.target.owner_key().expect("target key"))
    }

    /// THE STORE MOVES THE WRITER'S OWN RECORD INSIDE ITS MARKED WRITE, ONCE
    /// PER REVISION. A member that pursues an item writes it with its name.
    /// At each of the four sites its own record, baselined at the item's
    /// revision, stands at the revision the write made when the write is
    /// answered: one write of the row, no mark, no start, and a turn start
    /// offered for the binding owes nothing. A claim and a readiness
    /// observation that refresh the item first move it by two revisions in
    /// one call, and the record is moved over both. Nothing is told to the
    /// ledger after the commit.
    #[tokio::test]
    async fn attention_item_write_moves_its_writers_own_record_once_per_revision() {
        let gate = Utc::now() + Duration::hours(1);

        for site in ITEM_WRITE_SITES {
            let scene = Durable::new(true);
            let (item, binding) = scene.gated_goal("written by its own pursuer", gate).await;
            let before = scene.row(&binding).expect("row");
            assert_eq!(before.weighing, baselined_at(item.revision));
            let written = write_item_through(
                scene.store.as_ref(),
                site,
                &item,
                gate,
                written_by(member_of(&binding)),
            )
            .await;
            assert!(written.is_ok(), "{site:?}: the write: {written:?}");
            let written = written.expect("the write");
            assert_eq!(written.revision, item.revision + 1, "{site:?}");
            let after = scene.row(&binding).expect("row");
            assert_eq!(
                after.weighing,
                baselined_at(written.revision),
                "{site:?}: the writer's own record stands at the revision its write made"
            );
            assert_eq!(
                after.row_revision,
                before.row_revision + 1,
                "{site:?}: by one write of the row"
            );
            assert_eq!(after.marked_by, None, "{site:?}: and no mark");
            if site == ItemWriteSite::Update {
                assert_eq!(
                    scene.decide(&binding, &written, 0),
                    AttentionTurnStartDecision::UpToDate,
                    "the writer's own write owes it no turn"
                );
                // The answer is durable: a new store object over the same
                // file holds the item and the moved record together.
                let scene = scene.reopen();
                assert_eq!(scene.item(&written).await, written);
                assert_eq!(
                    scene.row(&binding).expect("row").weighing,
                    baselined_at(written.revision),
                    "the moved record is in the file with the write"
                );
                assert_eq!(
                    scene.decide(&binding, &written, 0),
                    AttentionTurnStartDecision::UpToDate
                );
            }
        }

        // Two revisions in one call: the refresh, then the claim or the
        // observation.
        for site in [ItemWriteSite::Claim, ItemWriteSite::Readiness] {
            let scene = Durable::new(true);
            let (item, binding) = scene
                .gated_goal("claimed or observed with a stale blocker count", gate)
                .await;
            leave_a_stale_blocker_count(&scene, &item);
            let item = scene.item(&item).await;
            let before = scene.row(&binding).expect("row");
            assert_eq!(before.weighing, baselined_at(item.revision));
            let written = write_item_through(
                scene.store.as_ref(),
                site,
                &item,
                gate,
                written_by(member_of(&binding)),
            )
            .await;
            assert!(written.is_ok(), "{site:?}: the write: {written:?}");
            let written = written.expect("the write");
            assert_eq!(
                written.revision,
                item.revision + 2,
                "{site:?}: the refresh and the step, in one call"
            );
            let after = scene.row(&binding).expect("row");
            assert_eq!(
                after.weighing,
                baselined_at(written.revision),
                "{site:?}: the record is moved over both revisions"
            );
            assert_eq!(after.row_revision, before.row_revision + 1);
            if site == ItemWriteSite::Readiness {
                assert_eq!(
                    scene.decide(&binding, &written, 0),
                    AttentionTurnStartDecision::UpToDate,
                    "a two-revision write of the writer's own owes it no turn"
                );
            }
        }

        // A record a completed turn left weighed moves like a baselined
        // one: it stays weighed, at the revision the write made, and the
        // count of starts does not move.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("written after its turn completed").await;
        let started = scene.start_a_turn(&binding, &item).await;
        scene
            .complete(&binding, started.revision, 0)
            .expect("the completion of a turn that wrote nothing");
        let before = scene.row(&binding).expect("row");
        assert_eq!(
            before.weighing.record,
            attention_dsl::AttentionWeighingRecord::Weighed
        );
        assert_eq!(before.weighing.weighed_item_revision, started.revision);
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &started,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the write");
        let after = scene.row(&binding).expect("row");
        assert_eq!(
            after.weighing,
            AttentionWeighing {
                weighed_item_revision: written.revision,
                ..before.weighing
            },
            "a weighed record moves to the written revision and nothing else changes"
        );
        assert_eq!(after.marked_by, None);
        assert_eq!(
            scene.decide(&binding, &written, 1),
            AttentionTurnStartDecision::UpToDate
        );
    }

    /// ANOTHER PURSUER'S RECORD NEVER ADVANCES ON SOMEBODY ELSE'S WRITE, AND
    /// WORK THAT WAS OWED BEFORE A WRITER'S OWN WRITE STAYS OWED. Two
    /// members pursue one item and one writes: its own record is moved,
    /// the other's is not: it takes the mark of another's write, and the
    /// other is owed exactly one turn. A writer whose own record already
    /// owed a turn (it stood behind the item, or was never weighed after
    /// another's write) leaves that record as stored by its own write:
    /// nothing is taken as weighed that was not. A writer whose own turn
    /// runs leaves its record started where it was started, and the store
    /// records the written revision beside it.
    #[tokio::test]
    async fn attention_item_write_never_advances_another_pursuers_record() {
        use attention_dsl::AttentionWeighingRecord as Record;
        let gate = Utc::now() + Duration::hours(1);

        let scene = Durable::new(true);
        let (item, one) = scene.goal("two pursuers, one writes").await;
        let other = scene.bind(&item, session_target()).await;
        let item = scene.item(&item).await;
        assert_eq!(
            scene.row(&other).expect("row").weighing,
            baselined_at(item.revision)
        );
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&one)),
        )
        .await
        .expect("a pursuer's write");
        assert_eq!(
            scene.row(&one).expect("row").weighing,
            baselined_at(written.revision),
            "the writer's own record is moved"
        );
        let others = scene.row(&other).expect("row").weighing;
        assert_eq!(
            others.record,
            Record::NeverWeighed,
            "the other pursuer's record is marked, not advanced"
        );
        assert_eq!(others.weighed_item_revision, 0);
        assert_eq!(
            scene.decide(&one, &written, 0),
            AttentionTurnStartDecision::UpToDate
        );
        assert_eq!(
            scene.decide(&other, &written, 0),
            AttentionTurnStartDecision::Started { starts: 1 },
            "the other pursuer is owed a turn"
        );
        scene
            .complete(&other, written.revision, 0)
            .expect("the completion of a turn that wrote nothing");
        assert_eq!(
            scene.decide(&other, &written, 1),
            AttentionTurnStartDecision::UpToDate,
            "and exactly one"
        );

        // The writer's own record stood behind the item before its write:
        // an earlier write nobody was named for. It is not moved over it.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("owed before its own write").await;
        let moved = scene.move_item(&item).await;
        let own = stored_ledger_row(&scene, &binding);
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &moved,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the write");
        assert_eq!(stored_ledger_row(&scene, &binding), own);
        assert_eq!(
            scene.decide(&binding, &written, 0),
            AttentionTurnStartDecision::Started { starts: 1 },
            "what was owed before the writer's own write is still owed"
        );

        // It was never weighed after another's write.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("marked before its own write").await;
        let marked = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(another_member()),
        )
        .await
        .expect("another member's write");
        assert_eq!(
            scene.row(&binding).expect("row").weighing.record,
            Record::NeverWeighed
        );
        let own = stored_ledger_row(&scene, &binding);
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &marked,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the write");
        assert_eq!(stored_ledger_row(&scene, &binding), own);
        assert_eq!(
            scene.decide(&binding, &written, 0),
            AttentionTurnStartDecision::Started { starts: 1 }
        );

        // Its own turn runs: the record stays started at the started
        // revision, with the count unmoved, and the written revision is
        // recorded beside it for the turn's completion.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("written during its own turn").await;
        let started = scene.start_a_turn(&binding, &item).await;
        let before = scene.row(&binding).expect("row");
        let own = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &started,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the write");
        let after = scene.row(&binding).expect("row");
        assert_eq!(
            after.weighing,
            AttentionWeighing {
                own_writes_through_item_revision: own.revision,
                ..before.weighing
            },
            "nothing of a started record moves but the turn's own writes"
        );
        assert_eq!(after.row_revision, before.row_revision + 1);
        assert_eq!(after.marked_by, None);
    }

    /// A MISSING OR UNREADABLE RECORD EXCUSES NOTHING, AND REFUSES ONLY THE
    /// WRITES ON ITS OWN ITEM. A writer whose own binding has no record
    /// writes: nothing is moved and no record is made, and a turn start
    /// offered for the binding answers that it has no record. A writer
    /// whose own record does not read is refused, naming the binding, with
    /// nothing committed: what that record holds cannot be said. Another
    /// binding's record that does not read, and a binding with a record
    /// whose body does not read, refuse every marked write on that one
    /// item, and a marked write on another item of the namespace is made.
    #[tokio::test]
    async fn attention_item_write_is_not_excused_by_a_missing_or_unreadable_record() {
        fn refused_naming(
            answer: &Result<WorkItem, AttentionMarkedWriteError>,
            binding: &WorkAttentionBinding,
        ) -> bool {
            matches!(
                answer,
                Err(AttentionMarkedWriteError::MarkNotMade { binding_id: Some(binding_id), .. })
                    if binding_id == binding.binding_id.as_str()
            )
        }
        let gate = Utc::now() + Duration::hours(1);

        // The writer's own binding has no record.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its own binding has no record").await;
        scene.remove_row(&binding);
        let rows = scene.ledger_rows();
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the write");
        assert_eq!(scene.ledger_rows(), rows, "no record is made or moved");
        assert_eq!(
            scene.decide(&binding, &written, 0),
            AttentionTurnStartDecision::NoRecord
        );

        // The writer's own record does not read.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its own record does not read").await;
        let damaged = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = '{'
                  WHERE binding_id = ?1",
                rusqlite::params![binding.binding_id.as_str()],
            )
            .expect("the record");
        assert_eq!(damaged, 1);
        let rows = scene.ledger_rows();
        let refused = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&binding)),
        )
        .await;
        assert!(refused_naming(&refused, &binding), "{refused:?}");
        assert_eq!(scene.item_read_again(&item).await, item);
        assert_eq!(scene.ledger_rows(), rows);

        // Another binding's record does not read: the marked write on that
        // one item is refused, and a marked write on another item of the
        // namespace is made.
        let scene = Durable::new(true);
        let (item, _) = scene.goal("beside a record that does not read").await;
        let other = scene.bind(&item, session_target()).await;
        let item = scene.item(&item).await;
        let (elsewhere, _) = scene.goal("another item of the namespace").await;
        let damaged = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = '{'
                  WHERE binding_id = ?1",
                rusqlite::params![other.binding_id.as_str()],
            )
            .expect("the record");
        assert_eq!(damaged, 1);
        let rows = scene.ledger_rows();
        for writer in [another_member(), operator()] {
            let refused = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                written_by(writer),
            )
            .await;
            assert!(refused_naming(&refused, &other), "{refused:?}");
            assert_eq!(scene.item_read_again(&item).await, item);
            assert_eq!(scene.ledger_rows(), rows);
        }
        let made = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &elsewhere,
            gate,
            written_by(another_member()),
        )
        .await
        .expect("a marked write on another item");
        assert_eq!(made.revision, elsewhere.revision + 1);

        // A binding with a record whose body does not read: the same, on
        // that one item only.
        let scene = Durable::new(true);
        let (item, _) = scene
            .goal("beside a binding with a record that does not read")
            .await;
        let other = scene.bind(&item, session_target()).await;
        let item = scene.item(&item).await;
        let (elsewhere, _) = scene.goal("another item of the namespace").await;
        damage_binding_beyond_json(&scene, &other);
        let rows = scene.ledger_rows();
        for writer in [another_member(), operator(), member_of(&other)] {
            let refused = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                &item,
                gate,
                written_by(writer),
            )
            .await;
            assert!(refused_naming(&refused, &other), "{refused:?}");
            assert_eq!(scene.item_read_again(&item).await, item);
            assert_eq!(scene.ledger_rows(), rows);
        }
        let made = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &elsewhere,
            gate,
            written_by(another_member()),
        )
        .await
        .expect("a marked write on another item");
        assert_eq!(made.revision, elsewhere.revision + 1);
    }

    /// Write `weighing` as the binding's stored record, as it is.
    fn store_weighing(
        scene: &Durable,
        binding: &WorkAttentionBinding,
        weighing: AttentionWeighing,
    ) {
        let changed = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = ?1 WHERE binding_id = ?2",
                rusqlite::params![
                    serde_json::to_string(&weighing).expect("json"),
                    binding.binding_id.as_str()
                ],
            )
            .expect("the record");
        assert_eq!(changed, 1);
    }

    /// A PAUSED BINDING'S RECORD THAT STANDS AT A REVISION IS LEFT AS STORED
    /// BY ANOTHER'S WRITE AND IS OWED ITS TURN AFTER THE RESUME. With no
    /// incomplete end on record the unweighed mark is not taken on a binding
    /// that is paused (it stores no mark; a stored mark is taken on a paused
    /// binding, see the row on a paused binding's marks), and nothing else
    /// moves another's record: one pursuer writes
    /// while the other's binding is paused, the other's stored row is
    /// byte-equal, and no start is made for a paused binding. Once the
    /// binding is resumed the first offer starts one turn, by the record's
    /// place behind the item, and exactly one.
    #[tokio::test]
    async fn attention_item_write_leaves_a_paused_other_pursuers_record_owed_after_the_resume() {
        let gate = Utc::now() + Duration::hours(1);
        let scene = Durable::new(true);
        let (item, one) = scene
            .goal("one pursuer paused while the other writes")
            .await;
        let other = scene.bind(&item, session_target()).await;
        let paused = pause(&scene, &other).await;
        let item = scene.item(&item).await;
        let others = stored_ledger_row(&scene, &paused);
        assert!(others.is_some());
        let written = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&one)),
        )
        .await
        .expect("the write");
        assert_eq!(
            scene.row(&one).expect("row").weighing,
            baselined_at(written.revision)
        );
        assert_eq!(
            stored_ledger_row(&scene, &paused),
            others,
            "a paused binding's record is neither marked nor moved"
        );
        assert_eq!(
            scene.decide(&paused, &written, 0),
            AttentionTurnStartDecision::NotActive
        );
        assert_eq!(stored_ledger_row(&scene, &paused), others);

        scene
            .service
            .resume_attention(crate::types::AttentionResumeRequest {
                binding_id: paused.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: paused.machine_state.revision,
            })
            .await
            .expect("resume");
        let resumed = binding_now(&scene, &paused).await;
        assert_eq!(
            scene.decide(&resumed, &written, 0),
            AttentionTurnStartDecision::Started { starts: 1 },
            "after the resume the turn for the other's write is owed"
        );
        scene
            .complete(&resumed, written.revision, 0)
            .expect("the completion of a turn that wrote nothing");
        assert_eq!(
            scene.decide(&resumed, &written, 1),
            AttentionTurnStartDecision::UpToDate,
            "and exactly one"
        );
    }

    /// A REFRESHING WRITE OVER AN EARLIER OBLIGATION MOVES NOTHING AT EITHER
    /// REVISION. A handle that holds no witness writes the item by one
    /// revision, which nobody marks: the pursuer's record stands behind. The
    /// pursuer's own claim, or its readiness observation, then refreshes a
    /// stale blocker count and takes its own step, two revisions in one
    /// call. The first application is refused, since the chain is broken,
    /// and the second is not attempted: the stored row is byte-equal, and
    /// one turn is owed, not two.
    #[tokio::test]
    async fn attention_item_write_over_an_earlier_obligation_moves_nothing_at_either_revision() {
        let gate = Utc::now() + Duration::hours(1);
        for site in [ItemWriteSite::Claim, ItemWriteSite::Readiness] {
            let scene = Durable::new(true);
            let (item, binding) = scene
                .gated_goal("owed before a refreshing write", gate)
                .await;
            let (next, event) = renamed(&item);
            let moved = scene
                .handle_with_no_witness()
                .update_item_cas(next, item.revision, event)
                .await
                .expect("the write through a handle with no witness");
            assert_eq!(moved.revision, item.revision + 1);
            leave_a_stale_blocker_count(&scene, &moved);
            let moved = scene.item(&moved).await;
            let own = stored_ledger_row(&scene, &binding);
            assert_eq!(
                scene.row(&binding).expect("row").weighing,
                baselined_at(item.revision),
                "{site:?}: the record stands behind the item before the write"
            );
            let written = write_item_through(
                scene.store.as_ref(),
                site,
                &moved,
                gate,
                written_by(member_of(&binding)),
            )
            .await;
            assert!(written.is_ok(), "{site:?}: the write: {written:?}");
            let written = written.expect("the write");
            assert_eq!(
                written.revision,
                moved.revision + 2,
                "{site:?}: the refresh and the step, in one call"
            );
            assert_eq!(
                stored_ledger_row(&scene, &binding),
                own,
                "{site:?}: the record is moved over neither revision"
            );
            // The claim site leaves the item claimed by another owner: no
            // turn starts beside that claim and nothing is settled by it;
            // the turn stays owed and starts once the claim is released.
            let current = if site == ItemWriteSite::Claim {
                let held = scene.decide(&binding, &written, 0);
                assert!(
                    !matches!(
                        held,
                        AttentionTurnStartDecision::Started { .. }
                            | AttentionTurnStartDecision::UpToDate
                    ),
                    "beside another owner's claim nothing starts and nothing is settled: {held:?}"
                );
                assert_eq!(stored_ledger_row(&scene, &binding), own);
                scene.release(&written).await
            } else {
                written
            };
            assert_eq!(
                scene.decide(&binding, &current, 0),
                AttentionTurnStartDecision::Started { starts: 1 },
                "{site:?}: one turn is owed"
            );
            scene
                .complete(&binding, current.revision, 0)
                .expect("the completion of a turn that wrote nothing");
            assert_eq!(
                scene.decide(&binding, &current, 1),
                AttentionTurnStartDecision::UpToDate,
                "{site:?}: and not two"
            );
        }
    }

    /// THE WRITER'S OWN WRITE MOVES NO RECORD THAT IS UNRESOLVED OR THAT THE
    /// LEDGER DOES NOT CARRY. An unresolved record (what a binding older
    /// than the ledger is given), a record of an older epoch, and a row
    /// that does not name its binding: the writer's own named write is
    /// made, the stored row is byte-equal, and an offer answers what it
    /// answered before the write: unresolved, or untrusted. The refusal of
    /// a move is no satisfaction of what the record owes.
    #[tokio::test]
    async fn attention_item_write_moves_no_unresolved_or_untrusted_record_of_its_writer() {
        let gate = Utc::now() + Duration::hours(1);
        async fn own_write_changes_nothing(
            scene: &Durable,
            item: &WorkItem,
            binding: &WorkAttentionBinding,
            gate: DateTime<Utc>,
            answer: AttentionTurnStartDecision,
        ) {
            let own = stored_ledger_row(scene, binding);
            assert!(own.is_some());
            assert_eq!(scene.decide(binding, item, 0), answer);
            let written = write_item_through(
                scene.store.as_ref(),
                ItemWriteSite::Update,
                item,
                gate,
                written_by(member_of(binding)),
            )
            .await
            .expect("the writer's own write is made");
            assert_eq!(written.revision, item.revision + 1);
            assert_eq!(stored_ledger_row(scene, binding), own);
            assert_eq!(scene.decide(binding, &written, 0), answer);
            assert_eq!(stored_ledger_row(scene, binding), own);
        }

        // An unresolved record.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its own record is unresolved").await;
        store_weighing(&scene, &binding, unresolved());
        own_write_changes_nothing(
            &scene,
            &item,
            &binding,
            gate,
            AttentionTurnStartDecision::Unresolved,
        )
        .await;

        // A record of an older epoch: the ledger was declared restored
        // after the record was written.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its own record is of an older epoch").await;
        scene
            .store
            .declare_attention_weighing_restored()
            .expect("the declared restore");
        own_write_changes_nothing(
            &scene,
            &item,
            &binding,
            gate,
            AttentionTurnStartDecision::Untrusted,
        )
        .await;

        // A row that does not name its binding's target.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("its row names another target").await;
        let changed = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET target_key = 'session:another' WHERE binding_id = ?1",
                rusqlite::params![binding.binding_id.as_str()],
            )
            .expect("the row's target key");
        assert_eq!(changed, 1);
        own_write_changes_nothing(
            &scene,
            &item,
            &binding,
            gate,
            AttentionTurnStartDecision::Untrusted,
        )
        .await;
    }

    /// A MARKED WRITE THAT FAILS MOVES NO RECORD. The move of the writer's
    /// own record is part of the write's transaction: a write refused for a
    /// stale revision, a write whose mark for another record cannot be
    /// made after the writer's own record was moved, and a write whose
    /// commit call fails each leave the writer's own row as it was stored.
    #[tokio::test]
    async fn attention_item_write_that_fails_moves_no_record() {
        let gate = Utc::now() + Duration::hours(1);

        // A stale revision.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("written twice from one reading").await;
        let first = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the first write");
        let own = stored_ledger_row(&scene, &binding);
        let stale = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&binding)),
        )
        .await;
        assert!(
            matches!(
                stale,
                Err(AttentionMarkedWriteError::Write(
                    WorkGraphError::StaleRevision { .. }
                ))
            ),
            "{stale:?}"
        );
        assert_eq!(stored_ledger_row(&scene, &binding), own);
        assert_eq!(scene.item_read_again(&first).await, first);

        // The writer's own record is moved in the transaction, and then the
        // mark of another record cannot be made: the move goes with it.
        let scene = Durable::new(true);
        let (item, pursuer) = scene.goal("pursued by one, reviewed by another").await;
        let current = scene.item(&item).await;
        let holder = scene
            .service
            .bind_goal_attention(GoalBindExistingRequest {
                item_id: current.id.clone(),
                expected_item_revision: current.revision,
                realm_id: None,
                namespace: None,
                target: session_target(),
                mode: WorkAttentionMode::Review,
                delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                projection_policy: AttentionProjectionPolicy::default(),
            })
            .await
            .expect("bind")
            .attention;
        let item = scene.item(&item).await;
        let damaged = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = '{'
                  WHERE binding_id = ?1",
                rusqlite::params![pursuer.binding_id.as_str()],
            )
            .expect("the record");
        assert_eq!(damaged, 1);
        let own = stored_ledger_row(&scene, &holder);
        let not_made = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&holder)),
        )
        .await;
        assert!(
            matches!(
                &not_made,
                Err(AttentionMarkedWriteError::MarkNotMade { binding_id: Some(binding_id), .. })
                    if binding_id == pursuer.binding_id.as_str()
            ),
            "{not_made:?}"
        );
        assert_eq!(stored_ledger_row(&scene, &holder), own);
        assert_eq!(scene.item_read_again(&item).await, item);

        // The commit call fails.
        let scene = Durable::new(true);
        let (item, binding) = scene.goal("the commit call fails").await;
        refuse_commit_calls_that_move_an_item(&scene);
        let own = stored_ledger_row(&scene, &binding);
        let not_known = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&binding)),
        )
        .await;
        assert!(
            matches!(
                not_known,
                Err(AttentionMarkedWriteError::CommitNotKnown { .. })
            ),
            "{not_known:?}"
        );
        assert_eq!(stored_ledger_row(&scene, &binding), own);
        assert_eq!(scene.item_read_again(&item).await, item);
    }

    /// THE MEMORY STORE MOVES THE WRITER'S OWN RECORD UNDER THE WRITE'S LOCK,
    /// BY THE SAME RULES. One revision at each site and two for a claim or
    /// an observation that refreshes the item; another pursuer's record is
    /// marked, not advanced, and is owed a turn; a paused pursuer's record
    /// is as it was and is owed its turn after the resume; a record that
    /// already owed a turn is
    /// not moved; a writer whose binding has no record moves nothing; and a
    /// write that is refused moves nothing.
    #[tokio::test]
    async fn attention_item_write_in_the_memory_store_moves_its_writers_own_record() {
        struct Memory {
            store: Arc<MemoryWorkGraphStore>,
            service: WorkGraphService,
        }
        async fn new_memory() -> Memory {
            let store = Arc::new(MemoryWorkGraphStore::new());
            store
                .hold_attention_continuity_witness(Arc::new(KeptWitness::default()))
                .await;
            assert_eq!(
                store.ensure_attention_weighing_ledger().await,
                AttentionLedgerCreation::CreatedEnrolled
            );
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            Memory { store, service }
        }
        async fn goal(
            memory: &Memory,
            title: &str,
            not_before: Option<DateTime<Utc>>,
        ) -> (WorkItem, WorkAttentionBinding) {
            let goal = memory
                .service
                .create_goal(GoalCreateRequest {
                    not_before,
                    ..goal_request(title, WorkAttentionMode::Pursue, session_target())
                })
                .await
                .expect("create goal");
            (goal.item, goal.attention)
        }
        async fn row_of(
            memory: &Memory,
            binding: &WorkAttentionBinding,
        ) -> Option<AttentionLedgerRow> {
            let key = super::attention_key(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
            );
            memory
                .store
                .inner
                .read()
                .await
                .attention_weighing
                .get(&key)
                .cloned()
        }
        async fn offered(
            memory: &Memory,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
        ) -> AttentionTurnStartDecision {
            memory
                .store
                .inner
                .write()
                .await
                .decide_attention_turn_start(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    AttentionTurnStartOffer {
                        expected_binding_revision: binding.machine_state.revision,
                        projected_item_revision: item.revision,
                        offered_starts: 0,
                        turn_starts_enabled: true,
                        handover_target: TARGET.to_string(),
                    },
                    Utc::now(),
                )
                .expect("decision")
        }
        let gate = Utc::now() + Duration::hours(1);

        // One revision, at each site.
        for site in ITEM_WRITE_SITES {
            let memory = new_memory().await;
            let (item, binding) = goal(&memory, "written by its own pursuer", Some(gate)).await;
            let before = row_of(&memory, &binding).await.expect("row");
            assert_eq!(before.weighing, baselined_at(item.revision));
            let written = write_item_through(
                memory.store.as_ref(),
                site,
                &item,
                gate,
                written_by(member_of(&binding)),
            )
            .await;
            assert!(written.is_ok(), "{site:?}: the write: {written:?}");
            let written = written.expect("the write");
            assert_eq!(written.revision, item.revision + 1, "{site:?}");
            let after = row_of(&memory, &binding).await.expect("row");
            assert_eq!(
                after.weighing,
                baselined_at(written.revision),
                "{site:?}: the writer's own record stands at the revision its write made"
            );
            assert_eq!(after.marked_by, None);
            if site == ItemWriteSite::Update {
                assert_eq!(
                    offered(&memory, &binding, &written).await,
                    AttentionTurnStartDecision::UpToDate
                );
            }
        }

        // Two revisions in one call.
        for site in [ItemWriteSite::Claim, ItemWriteSite::Readiness] {
            let memory = new_memory().await;
            let (item, binding) = goal(&memory, "a stale blocker count", Some(gate)).await;
            let key = super::item_key(&item.realm_id, &item.namespace, &item.id);
            let item = {
                let mut state = memory.store.inner.write().await;
                let stored = state.items.get_mut(&key).expect("the stored item");
                stored.machine_state.unresolved_blocker_count = 1;
                stored.clone()
            };
            let written = write_item_through(
                memory.store.as_ref(),
                site,
                &item,
                gate,
                written_by(member_of(&binding)),
            )
            .await;
            assert!(written.is_ok(), "{site:?}: the write: {written:?}");
            let written = written.expect("the write");
            assert_eq!(written.revision, item.revision + 2, "{site:?}");
            assert_eq!(
                row_of(&memory, &binding).await.expect("row").weighing,
                baselined_at(written.revision),
                "{site:?}: the record is moved over both revisions"
            );
        }

        // Another pursuer's record is marked, not advanced, and it is owed
        // a turn.
        let memory = new_memory().await;
        let (item, one) = goal(&memory, "two pursuers, one writes", None).await;
        let other = memory
            .service
            .bind_goal_attention(GoalBindExistingRequest {
                item_id: item.id.clone(),
                expected_item_revision: item.revision,
                realm_id: None,
                namespace: None,
                target: session_target(),
                mode: WorkAttentionMode::Pursue,
                delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                projection_policy: AttentionProjectionPolicy::default(),
            })
            .await
            .expect("bind")
            .attention;
        let others = row_of(&memory, &other).await;
        assert!(others.is_some());
        let written = write_item_through(
            memory.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&one)),
        )
        .await
        .expect("a pursuer's write");
        assert_eq!(
            row_of(&memory, &one).await.expect("row").weighing,
            baselined_at(written.revision)
        );
        let others = row_of(&memory, &other).await.expect("row");
        assert_eq!(
            others.weighing.record,
            attention_dsl::AttentionWeighingRecord::NeverWeighed
        );
        assert_eq!(others.weighing.weighed_item_revision, 0);
        assert_eq!(
            offered(&memory, &other, &written).await,
            AttentionTurnStartDecision::Started { starts: 1 },
            "the other pursuer is owed a turn"
        );

        // A record that stood behind the item before the writer's own write
        // is not moved over what was owed.
        let memory = new_memory().await;
        let (item, binding) = goal(&memory, "owed before its own write", None).await;
        let moved = memory
            .service
            .update(UpdateWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                title: Some("moved by a write nobody was named for".to_string()),
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: None,
                not_before: None,
                snoozed_until: None,
                finish_by: None,
                external_refs: Vec::new(),
            })
            .await
            .expect("the plain write");
        let own = row_of(&memory, &binding).await;
        let written = write_item_through(
            memory.store.as_ref(),
            ItemWriteSite::Update,
            &moved,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the write");
        assert_eq!(row_of(&memory, &binding).await, own);
        assert_eq!(
            offered(&memory, &binding, &written).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );

        // A writer whose binding has no record moves nothing and makes none.
        let memory = new_memory().await;
        let (item, binding) = goal(&memory, "its own binding has no record", None).await;
        let key = super::attention_key(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
        );
        assert!(
            memory
                .store
                .inner
                .write()
                .await
                .attention_weighing
                .remove(&key)
                .is_some()
        );
        let written = write_item_through(
            memory.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the write");
        assert_eq!(row_of(&memory, &binding).await, None);
        assert_eq!(
            offered(&memory, &binding, &written).await,
            AttentionTurnStartDecision::NoRecord
        );

        // A write that is refused moves nothing.
        let memory = new_memory().await;
        let (item, binding) = goal(&memory, "written twice from one reading", None).await;
        write_item_through(
            memory.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the first write");
        let own = row_of(&memory, &binding).await;
        let stale = write_item_through(
            memory.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&binding)),
        )
        .await;
        assert!(
            matches!(
                stale,
                Err(AttentionMarkedWriteError::Write(
                    WorkGraphError::StaleRevision { .. }
                ))
            ),
            "{stale:?}"
        );
        assert_eq!(row_of(&memory, &binding).await, own);

        // Another pursuer whose binding is paused, its record baselined: the
        // unweighed mark is not taken on a paused binding and
        // nothing else moves it, so its record is as it was; after the
        // resume the first offer starts one turn.
        let memory = new_memory().await;
        let (item, one) = goal(&memory, "one pursuer paused while the other writes", None).await;
        let other = memory
            .service
            .bind_goal_attention(GoalBindExistingRequest {
                item_id: item.id.clone(),
                expected_item_revision: item.revision,
                realm_id: None,
                namespace: None,
                target: session_target(),
                mode: WorkAttentionMode::Pursue,
                delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                projection_policy: AttentionProjectionPolicy::default(),
            })
            .await
            .expect("bind")
            .attention;
        memory
            .service
            .pause_attention(AttentionPauseRequest {
                binding_id: other.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: other.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause");
        async fn binding_as_stored(
            memory: &Memory,
            binding: &WorkAttentionBinding,
        ) -> WorkAttentionBinding {
            memory
                .service
                .attention_binding(AttentionBindingRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the binding")
                .attention
        }
        let paused = binding_as_stored(&memory, &other).await;
        let others = row_of(&memory, &paused).await;
        assert!(others.is_some());
        let written = write_item_through(
            memory.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(member_of(&one)),
        )
        .await
        .expect("the write");
        assert_eq!(
            row_of(&memory, &paused).await,
            others,
            "a paused binding's record is neither marked nor moved"
        );
        memory
            .service
            .resume_attention(crate::types::AttentionResumeRequest {
                binding_id: paused.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: paused.machine_state.revision,
            })
            .await
            .expect("resume");
        let resumed = binding_as_stored(&memory, &paused).await;
        assert_eq!(
            offered(&memory, &resumed, &written).await,
            AttentionTurnStartDecision::Started { starts: 1 },
            "after the resume the turn for the other's write is owed"
        );
        memory
            .store
            .complete_attention_turn(
                &resumed.work_ref.realm_id,
                &resumed.work_ref.namespace,
                &resumed.binding_id,
                written.revision,
                0,
                written.revision,
            )
            .await
            .expect("the completion of a turn that wrote nothing");
        assert_eq!(
            memory
                .store
                .decide_attention_turn_start(
                    &resumed.work_ref.realm_id,
                    &resumed.work_ref.namespace,
                    &resumed.binding_id,
                    AttentionTurnStartOffer {
                        expected_binding_revision: resumed.machine_state.revision,
                        projected_item_revision: written.revision,
                        offered_starts: 1,
                        turn_starts_enabled: true,
                        handover_target: TARGET.to_string(),
                    },
                )
                .await
                .expect("decision"),
            AttentionTurnStartDecision::UpToDate,
            "and exactly one"
        );
    }

    // --- the started turn's own writes, and what a completion clears ---

    /// One store of each kind under the same rows: the durable store over a
    /// file of its own and the memory store, each with a ledger and a
    /// witness.
    enum Kept {
        Durable(Durable),
        Memory {
            store: Arc<MemoryWorkGraphStore>,
            service: WorkGraphService,
        },
    }

    impl Kept {
        async fn both() -> [Self; 2] {
            let store = Arc::new(MemoryWorkGraphStore::new());
            store
                .hold_attention_continuity_witness(Arc::new(KeptWitness::default()))
                .await;
            assert_eq!(
                store.ensure_attention_weighing_ledger().await,
                AttentionLedgerCreation::CreatedEnrolled
            );
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            [
                Self::Durable(Durable::new(true)),
                Self::Memory { store, service },
            ]
        }

        fn name(&self) -> &'static str {
            match self {
                Self::Durable(_) => "the durable store",
                Self::Memory { .. } => "the memory store",
            }
        }

        fn store(&self) -> &dyn WorkGraphStore {
            match self {
                Self::Durable(scene) => scene.store.as_ref(),
                Self::Memory { store, .. } => store.as_ref(),
            }
        }

        fn service(&self) -> &WorkGraphService {
            match self {
                Self::Durable(scene) => &scene.service,
                Self::Memory { service, .. } => service,
            }
        }

        /// What a restart reads: a new store object over the same file. The
        /// memory store has no restart.
        fn reopened(self) -> Self {
            match self {
                Self::Durable(scene) => Self::Durable(scene.reopen()),
                memory @ Self::Memory { .. } => memory,
            }
        }

        /// A goal one member pursues; with `gate` it waits for that time,
        /// so that a readiness observation at the gate moves it.
        async fn goal(
            &self,
            title: &str,
            gate: Option<DateTime<Utc>>,
        ) -> (WorkItem, WorkAttentionBinding) {
            let goal = self
                .service()
                .create_goal(GoalCreateRequest {
                    not_before: gate,
                    ..goal_request(title, WorkAttentionMode::Pursue, session_target())
                })
                .await
                .expect("create goal");
            (goal.item, goal.attention)
        }

        async fn item(&self, item: &WorkItem) -> WorkItem {
            self.service()
                .get(None, None, item.id.clone())
                .await
                .expect("item")
        }

        async fn binding_now(&self, binding: &WorkAttentionBinding) -> WorkAttentionBinding {
            self.service()
                .attention_binding(AttentionBindingRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the binding")
                .attention
        }

        async fn row(&self, binding: &WorkAttentionBinding) -> AttentionLedgerRow {
            match self {
                Self::Durable(scene) => scene.row(binding).expect("row"),
                Self::Memory { store, .. } => {
                    let key = super::attention_key(
                        &binding.work_ref.realm_id,
                        &binding.work_ref.namespace,
                        &binding.binding_id,
                    );
                    store
                        .inner
                        .read()
                        .await
                        .attention_weighing
                        .get(&key)
                        .cloned()
                        .expect("row")
                }
            }
        }

        async fn decide(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
        ) -> AttentionTurnStartDecision {
            match self {
                Self::Durable(scene) => scene.decide(binding, item, offered_starts),
                Self::Memory { store, .. } => store
                    .decide_attention_turn_start(
                        &binding.work_ref.realm_id,
                        &binding.work_ref.namespace,
                        &binding.binding_id,
                        AttentionTurnStartOffer {
                            expected_binding_revision: binding.machine_state.revision,
                            projected_item_revision: item.revision,
                            offered_starts,
                            turn_starts_enabled: true,
                            handover_target: TARGET.to_string(),
                        },
                    )
                    .await
                    .expect("decision"),
            }
        }

        /// The completion of the start made at `started_revision` under
        /// `offered_starts`, with the value its caller passes for how far
        /// the turn wrote.
        async fn complete(
            &self,
            binding: &WorkAttentionBinding,
            started_revision: u64,
            offered_starts: u64,
            callers_value: u64,
        ) -> AttentionWeighing {
            let completed = match self {
                Self::Durable(scene) => {
                    scene.complete_through(binding, started_revision, offered_starts, callers_value)
                }
                Self::Memory { store, .. } => {
                    store
                        .complete_attention_turn(
                            &binding.work_ref.realm_id,
                            &binding.work_ref.namespace,
                            &binding.binding_id,
                            started_revision,
                            offered_starts,
                            callers_value,
                        )
                        .await
                }
            };
            assert!(
                completed.is_ok(),
                "{}: the completion: {completed:?}",
                self.name()
            );
            completed.expect("the completion")
        }

        async fn withdraw(
            &self,
            binding: &WorkAttentionBinding,
            started_revision: u64,
            offered_starts: u64,
        ) -> AttentionWeighing {
            let withdrawn = match self {
                Self::Durable(scene) => withdraw(scene, binding, started_revision, offered_starts),
                Self::Memory { store, .. } => {
                    store
                        .withdraw_attention_turn_start(
                            &binding.work_ref.realm_id,
                            &binding.work_ref.namespace,
                            &binding.binding_id,
                            started_revision,
                            offered_starts,
                        )
                        .await
                }
            };
            assert!(
                withdrawn.is_ok(),
                "{}: the withdrawal: {withdrawn:?}",
                self.name()
            );
            withdrawn.expect("the withdrawal")
        }

        async fn end(
            &self,
            binding: &WorkAttentionBinding,
            end: &AttentionTurnEnd,
        ) -> AttentionWeighing {
            let ended = match self {
                Self::Durable(scene) => end_turn(scene, binding, end),
                Self::Memory { store, .. } => {
                    store
                        .record_attention_turn_ended(
                            &binding.work_ref.realm_id,
                            &binding.work_ref.namespace,
                            &binding.binding_id,
                            end,
                        )
                        .await
                }
            };
            assert!(ended.is_ok(), "{}: the end: {ended:?}", self.name());
            ended.expect("the end")
        }

        /// One write of the item by the store's marked update, carrying
        /// `mark`.
        async fn written(&self, item: &WorkItem, mark: AttentionItemWriteMark) -> WorkItem {
            let written =
                write_item_through(self.store(), ItemWriteSite::Update, item, Utc::now(), mark)
                    .await;
            assert!(written.is_ok(), "{}: the write: {written:?}", self.name());
            let written = written.expect("the write");
            assert_eq!(written.revision, item.revision + 1);
            written
        }

        /// A write that carries nothing for the ledger: the service's own
        /// update on a host that did not say who writes.
        async fn plain_write(&self, item: &WorkItem) -> WorkItem {
            self.service()
                .update(UpdateWorkItemRequest {
                    id: item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    title: Some(format!("{} (moved)", item.title)),
                    description: None,
                    priority: None,
                    completion_policy: None,
                    labels: None,
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    finish_by: None,
                    external_refs: Vec::new(),
                })
                .await
                .expect("the plain write")
        }

        /// A readiness observation or a claim at `gate` over a stale blocker
        /// count: the call refreshes the item and then takes its own step,
        /// two revisions in one call.
        async fn written_over_a_stale_blocker_count(
            &self,
            site: ItemWriteSite,
            item: &WorkItem,
            gate: DateTime<Utc>,
            mark: AttentionItemWriteMark,
        ) -> WorkItem {
            let item = match self {
                Self::Durable(scene) => {
                    leave_a_stale_blocker_count(scene, item);
                    scene.item(item).await
                }
                Self::Memory { store, .. } => {
                    let key = super::item_key(&item.realm_id, &item.namespace, &item.id);
                    let mut state = store.inner.write().await;
                    let stored = state.items.get_mut(&key).expect("the stored item");
                    stored.machine_state.unresolved_blocker_count = 1;
                    stored.clone()
                }
            };
            let written = write_item_through(self.store(), site, &item, gate, mark).await;
            assert!(written.is_ok(), "{}: the write: {written:?}", self.name());
            let written = written.expect("the write");
            assert_eq!(
                written.revision,
                item.revision + 2,
                "{}, {site:?}: the refresh and the step, in one call",
                self.name()
            );
            written
        }

        /// Another member's named write, and the turn it owes the binding,
        /// started under `offered_starts`. The item as that write left it:
        /// the revision the turn is started at.
        async fn start_for_anothers_write(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
        ) -> WorkItem {
            let written = self.written(item, written_by(another_member())).await;
            assert_eq!(
                self.decide(binding, &written, offered_starts).await,
                AttentionTurnStartDecision::Started {
                    starts: offered_starts + 1
                },
                "{}: another member's write owes the binding a turn",
                self.name()
            );
            written
        }
    }

    /// What the rows read of a record: its value, the revision it stands
    /// at, the marked revision and the count of starts.
    fn standing(
        weighing: &AttentionWeighing,
    ) -> (attention_dsl::AttentionWeighingRecord, u64, u64, u64) {
        (
            weighing.record,
            weighing.weighed_item_revision,
            weighing.marked_item_revision,
            weighing.starts,
        )
    }

    /// THE STORE RECORDS A STARTED TURN'S OWN WRITES, AND THEY OWE NO SECOND
    /// TURN. Another member's write starts a turn for a pursuing member.
    /// Inside the turn the member writes the item with its name: the
    /// record stays started at the started revision, with no mark and the
    /// count unmoved. The completion leaves the record weighed at the
    /// revision the member's own write made, whatever value its caller
    /// passes (the started revision or the item's: the stored record is the
    /// same), and no second turn starts, at the next offer or after a
    /// restart. A readiness observation, and a claim, that refresh the item
    /// first are the member's own at both revisions. Two turns in a row that
    /// each
    /// write once are two starts, not three.
    #[tokio::test]
    async fn attention_started_turns_own_writes_are_recorded_by_the_store_and_owe_no_turn() {
        use attention_dsl::AttentionWeighingRecord as Record;
        let gate = Utc::now() + Duration::hours(1);

        for kept in Kept::both().await {
            let store = kept.name();

            // One write inside the turn; the caller's value twice.
            let mut left = Vec::new();
            for past_the_start in [0, 1] {
                let (item, binding) = kept.goal("its turn writes it once", None).await;
                let started = kept.start_for_anothers_write(&binding, &item, 0).await;
                let own = kept
                    .written(&started, written_by(member_of(&binding)))
                    .await;
                let during = kept.row(&binding).await;
                assert_eq!(
                    standing(&during.weighing),
                    (Record::Started, started.revision, 0, 1),
                    "{store}: the record stays started at the started revision"
                );
                assert_eq!(during.marked_by, None, "{store}");
                assert_eq!(
                    during.weighing.own_writes_through_item_revision, own.revision,
                    "{store}: and holds the revision its turn's own write made"
                );
                let weighed = kept
                    .complete(
                        &binding,
                        started.revision,
                        0,
                        started.revision + past_the_start,
                    )
                    .await;
                assert_eq!(
                    standing(&weighed),
                    (Record::Weighed, own.revision, 0, 1),
                    "{store}: weighed at the revision the turn's own write made"
                );
                assert_eq!(
                    kept.decide(&binding, &own, 1).await,
                    AttentionTurnStartDecision::UpToDate,
                    "{store}: the turn's own write owes no second turn"
                );
                left.push(weighed);
            }
            assert_eq!(
                left[0], left[1],
                "{store}: the caller's value changes nothing of the stored record"
            );

            // Two revisions in one call, both the member's own: a readiness
            // observation, and a claim, that refresh the item first. The
            // claim leaves the item claimed by another owner, so what a
            // start entry answers after it is the claim's to say; the
            // record is asserted for both.
            for site in [ItemWriteSite::Readiness, ItemWriteSite::Claim] {
                let (item, binding) = kept
                    .goal("its turn writes it over a stale count", Some(gate))
                    .await;
                let started = kept.start_for_anothers_write(&binding, &item, 0).await;
                let own = kept
                    .written_over_a_stale_blocker_count(
                        site,
                        &started,
                        gate,
                        written_by(member_of(&binding)),
                    )
                    .await;
                let during = kept.row(&binding).await.weighing;
                assert_eq!(
                    (standing(&during), during.own_writes_through_item_revision),
                    ((Record::Started, started.revision, 0, 1), own.revision),
                    "{store}, {site:?}: the store recorded both revisions of the call"
                );
                let weighed = kept
                    .complete(&binding, started.revision, 0, started.revision)
                    .await;
                assert_eq!(
                    standing(&weighed),
                    (Record::Weighed, own.revision, 0, 1),
                    "{store}, {site:?}: both revisions of the refreshing call are the turn's own"
                );
                if site == ItemWriteSite::Readiness {
                    assert_eq!(
                        kept.decide(&binding, &own, 1).await,
                        AttentionTurnStartDecision::UpToDate,
                        "{store}"
                    );
                }
            }

            // Two turns in a row that each write once.
            let (item, binding) = kept.goal("two turns that each write once", None).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let own = kept
                .written(&started, written_by(member_of(&binding)))
                .await;
            kept.complete(&binding, started.revision, 0, started.revision)
                .await;
            assert_eq!(
                kept.decide(&binding, &own, 1).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}: nothing is owed after the first turn"
            );
            let started = kept.start_for_anothers_write(&binding, &own, 1).await;
            let own = kept
                .written(&started, written_by(member_of(&binding)))
                .await;
            let weighed = kept
                .complete(&binding, started.revision, 1, started.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, own.revision, 0, 2),
                "{store}: two starts"
            );
            assert_eq!(
                kept.decide(&binding, &own, 2).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}: and no third"
            );
            let kept = kept.reopened();
            assert_eq!(
                kept.decide(&binding, &own, 2).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}: nor after a restart"
            );
            assert_eq!(
                standing(&kept.row(&binding).await.weighing),
                standing(&weighed)
            );
        }
    }

    /// A COMPLETION CLEARS ONLY WHAT THE STORE RECORDED. Whatever a turn's
    /// caller says of how far the turn wrote, the completion leaves the
    /// record at what the store itself recorded inside the item's writes:
    ///
    /// - a write that carries nothing for the ledger, and a write that
    ///   names nobody, made during the turn: the store cannot prove whose
    ///   it was, the record is weighed at the started revision, and one
    ///   more turn is owed, exactly one;
    /// - a named write by another (a member, the host's operator, a holder
    ///   of another mode) during the turn: the started record takes the
    ///   mark with the writer's name, the completion keeps both, one more
    ///   turn starts for it, and after that turn nothing is owed;
    /// - another's write before the turn's own: the chain from the started
    ///   revision is broken at once, the turn's own write is not recorded,
    ///   and exactly one more turn is owed;
    /// - the turn's own write, then another's, then the turn's own again:
    ///   what the store recorded ends before the other's write.
    ///
    /// The caller's value is passed at the started revision and at the
    /// item's, and the stored record is the same.
    #[tokio::test]
    async fn attention_completion_clears_only_what_the_store_recorded() {
        use attention_dsl::AttentionWeighingRecord as Record;

        for kept in Kept::both().await {
            let store = kept.name();

            // A write nobody is named for, during the turn.
            for named_nobody in [false, true] {
                let (item, binding) = kept.goal("written by nobody named, in a turn", None).await;
                let started = kept.start_for_anothers_write(&binding, &item, 0).await;
                let other = if named_nobody {
                    kept.written(&started, written_by_nobody_named()).await
                } else {
                    kept.plain_write(&started).await
                };
                let weighed = kept
                    .complete(&binding, started.revision, 0, other.revision)
                    .await;
                assert_eq!(
                    standing(&weighed),
                    (Record::Weighed, started.revision, 0, 1),
                    "{store}: weighed at the started revision, whatever the caller says"
                );
                assert_eq!(
                    kept.decide(&binding, &other, 1).await,
                    AttentionTurnStartDecision::Started { starts: 2 },
                    "{store}: one more turn for a write the store cannot attribute"
                );
                kept.complete(&binding, other.revision, 1, other.revision)
                    .await;
                assert_eq!(
                    kept.decide(&binding, &other, 2).await,
                    AttentionTurnStartDecision::UpToDate,
                    "{store}: and exactly one"
                );
            }

            // A named write by another, during the turn.
            for writer in ["a member", "the operator", "a holder of another mode"] {
                let mut left = Vec::new();
                for callers_value_is_the_items in [false, true] {
                    let (item, binding) = kept.goal("written by another, in a turn", None).await;
                    let current = kept.item(&item).await;
                    let holder = kept
                        .service()
                        .bind_goal_attention(GoalBindExistingRequest {
                            item_id: current.id.clone(),
                            expected_item_revision: current.revision,
                            realm_id: None,
                            namespace: None,
                            target: session_target(),
                            mode: WorkAttentionMode::Review,
                            delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                            projection_policy: AttentionProjectionPolicy::default(),
                        })
                        .await
                        .expect("bind")
                        .attention;
                    let item = kept.item(&item).await;
                    let another = match writer {
                        "a member" => another_member(),
                        "the operator" => operator(),
                        _ => member_of(&holder),
                    };
                    let started = kept.start_for_anothers_write(&binding, &item, 0).await;
                    let foreign = kept.written(&started, written_by(another.clone())).await;
                    let during = kept.row(&binding).await;
                    assert_eq!(
                        standing(&during.weighing),
                        (Record::Started, started.revision, foreign.revision, 1),
                        "{store}, {writer}: the started record takes the mark"
                    );
                    assert_eq!(during.marked_by, Some(another.clone()), "{store}, {writer}");
                    let callers_value = if callers_value_is_the_items {
                        foreign.revision
                    } else {
                        started.revision
                    };
                    let weighed = kept
                        .complete(&binding, started.revision, 0, callers_value)
                        .await;
                    assert_eq!(
                        standing(&weighed),
                        (Record::Weighed, started.revision, foreign.revision, 1),
                        "{store}, {writer}: the completion keeps the mark"
                    );
                    assert_eq!(
                        kept.row(&binding).await.marked_by,
                        Some(another.clone()),
                        "{store}, {writer}: and the writer's name"
                    );
                    assert_eq!(
                        kept.decide(&binding, &foreign, 1).await,
                        AttentionTurnStartDecision::Started { starts: 2 },
                        "{store}, {writer}: one more turn, for the other's write"
                    );
                    let second = kept
                        .complete(&binding, foreign.revision, 1, foreign.revision)
                        .await;
                    assert_eq!(
                        standing(&second),
                        (Record::Weighed, foreign.revision, 0, 2),
                        "{store}, {writer}"
                    );
                    assert_eq!(kept.row(&binding).await.marked_by, None);
                    assert_eq!(
                        kept.decide(&binding, &foreign, 2).await,
                        AttentionTurnStartDecision::UpToDate,
                        "{store}, {writer}: and after that turn nothing is owed"
                    );
                    left.push(weighed);
                }
                assert_eq!(
                    left[0], left[1],
                    "{store}, {writer}: the caller's value changes nothing of the stored record"
                );
            }

            // Another's write, then the turn's own.
            let (item, binding) = kept.goal("another's write, then its own", None).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let foreign = kept.written(&started, written_by(operator())).await;
            let own = kept
                .written(&foreign, written_by(member_of(&binding)))
                .await;
            let weighed = kept
                .complete(&binding, started.revision, 0, own.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, started.revision, foreign.revision, 1),
                "{store}: nothing of the turn is recorded past another's write"
            );
            assert_eq!(kept.row(&binding).await.marked_by, Some(operator()));
            assert_eq!(
                kept.decide(&binding, &own, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{store}: one more turn, for the other's write"
            );
            let second = kept.complete(&binding, own.revision, 1, own.revision).await;
            assert_eq!(
                standing(&second),
                (Record::Weighed, own.revision, 0, 2),
                "{store}: the turn's own write added none"
            );
            assert_eq!(
                kept.decide(&binding, &own, 2).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}"
            );

            // The turn's own write, another's, the turn's own again; then
            // the turn the other's write owes, which writes once itself.
            let (item, binding) = kept.goal("its own, another's, its own again", None).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let first = kept
                .written(&started, written_by(member_of(&binding)))
                .await;
            let foreign = kept.written(&first, written_by(operator())).await;
            let again = kept
                .written(&foreign, written_by(member_of(&binding)))
                .await;
            let weighed = kept
                .complete(&binding, started.revision, 0, again.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, first.revision, foreign.revision, 1),
                "{store}: what the store recorded ends before the other's write"
            );
            assert_eq!(kept.row(&binding).await.marked_by, Some(operator()));
            assert_eq!(
                kept.decide(&binding, &again, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{store}"
            );
            let last = kept.written(&again, written_by(member_of(&binding))).await;
            let second = kept
                .complete(&binding, again.revision, 1, again.revision)
                .await;
            assert_eq!(
                standing(&second),
                (Record::Weighed, last.revision, 0, 2),
                "{store}: weighed at the second turn's own write, with no mark"
            );
            assert_eq!(kept.row(&binding).await.marked_by, None);
            assert_eq!(
                kept.decide(&binding, &last, 2).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}: exactly two starts"
            );
        }
    }

    /// THE OWN WRITES OF A START THAT DID NOT COMPLETE CLEAR NOTHING AND
    /// LEAVE NO CHAIN BEHIND. A member writes inside its turn and the start
    /// is then withdrawn, or its run ended having staged no request: the
    /// turn is owed again as after any such end, and the next start begins
    /// a chain of its own, so that turn's own write owes nothing. The run
    /// ends incomplete instead: the record is closed as after any
    /// incomplete end, a mark another's write left during the turn still
    /// owes its one turn, and the own write of the turn started for that
    /// mark is recorded although the mark it was started for still stands.
    #[tokio::test]
    async fn attention_own_writes_of_a_start_that_did_not_complete_clear_nothing() {
        use attention_dsl::AttentionWeighingRecord as Record;

        for kept in Kept::both().await {
            let store = kept.name();

            // Withdrawn after the member wrote; the next start is far past.
            let (item, binding) = kept
                .goal("written in a start that is withdrawn", None)
                .await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let own = kept
                .written(&started, written_by(member_of(&binding)))
                .await;
            let withdrawn = kept.withdraw(&binding, started.revision, 0).await;
            assert_eq!(
                standing(&withdrawn),
                (Record::NeverWeighed, 0, 0, 1),
                "{store}: the withdrawn turn is owed again"
            );
            let moved = kept.plain_write(&own).await;
            let moved = kept.plain_write(&moved).await;
            let moved = kept.plain_write(&moved).await;
            assert_eq!(
                kept.decide(&binding, &moved, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{store}"
            );
            let own = kept.written(&moved, written_by(member_of(&binding))).await;
            let weighed = kept
                .complete(&binding, moved.revision, 1, moved.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, own.revision, 0, 2),
                "{store}: the second start's own write is recorded from that start"
            );
            assert_eq!(
                kept.decide(&binding, &own, 2).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}"
            );

            // The run ended having staged no request.
            let (item, binding) = kept.goal("written in a start that never ran", None).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let own = kept
                .written(&started, written_by(member_of(&binding)))
                .await;
            let ended = kept
                .end(&binding, &never_staged_end(started.revision, 0))
                .await;
            assert_eq!(
                standing(&ended),
                (Record::NeverWeighed, 0, 0, 1),
                "{store}: owed again, as after a withdrawal"
            );
            assert_eq!(
                kept.decide(&binding, &own, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{store}: the member's own write cleared nothing"
            );

            // The run ended incomplete; nobody else wrote.
            let (item, binding) = kept
                .goal("written in a start that ended incomplete", None)
                .await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let own = kept
                .written(&started, written_by(member_of(&binding)))
                .await;
            let ended = kept
                .end(&binding, &incomplete_end(started.revision, 0))
                .await;
            assert_eq!(
                standing(&ended),
                (Record::EndedIncomplete, started.revision, 0, 1),
                "{store}"
            );
            assert_eq!(ended.incomplete_end_starts, 1);
            assert_eq!(
                kept.decide(&binding, &own, 1).await,
                AttentionTurnStartDecision::EndedIncomplete,
                "{store}: closed, as after any incomplete end"
            );

            // The run ended incomplete after another's write was marked in
            // it; the turn that mark owes writes once itself.
            let (item, binding) = kept
                .goal("written by both in a start that ended incomplete", None)
                .await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let own = kept
                .written(&started, written_by(member_of(&binding)))
                .await;
            let foreign = kept.written(&own, written_by(operator())).await;
            let ended = kept
                .end(&binding, &incomplete_end(started.revision, 0))
                .await;
            assert_eq!(
                standing(&ended),
                (
                    Record::EndedIncomplete,
                    started.revision,
                    foreign.revision,
                    1
                ),
                "{store}: the other's mark stands through the incomplete end"
            );
            assert_eq!(kept.row(&binding).await.marked_by, Some(operator()));
            assert_eq!(
                kept.decide(&binding, &foreign, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{store}: and owes its one turn"
            );
            let under_the_marker = kept.row(&binding).await.weighing;
            assert_eq!(
                standing(&under_the_marker),
                (Record::Started, foreign.revision, foreign.revision, 2),
                "{store}: a start under the marker keeps the mark it was made for"
            );
            let own = kept
                .written(&foreign, written_by(member_of(&binding)))
                .await;
            let weighed = kept
                .complete(&binding, foreign.revision, 1, foreign.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, own.revision, 0, 2),
                "{store}: the own write of a turn started for a mark is recorded"
            );
            assert_eq!(
                weighed.incomplete_end_starts, 1,
                "{store}: the marker stays"
            );
            assert_eq!(
                kept.decide(&binding, &own, 2).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}"
            );
        }
    }

    /// A STARTED RECORD WHOSE BINDING IS PAUSED OR REPLACED WHILE ITS TURN
    /// RUNS STAYS SOUND OVER THE TURN'S OWN WRITES. A paused binding's
    /// started record takes its member's own write like an active one, and
    /// the completion, which is taken in every phase, leaves it weighed at
    /// that write: nothing is owed after the resume. A binding that was
    /// replaced takes no write any more: the member's write is made, the
    /// record is left started at the started revision, and the completion
    /// leaves it weighed there.
    #[tokio::test]
    async fn attention_started_record_of_a_paused_or_replaced_binding_stays_sound() {
        use attention_dsl::AttentionWeighingRecord as Record;

        for kept in Kept::both().await {
            let store = kept.name();

            // Paused while its turn runs.
            let (item, binding) = kept.goal("paused while its turn runs", None).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            kept.service()
                .pause_attention(AttentionPauseRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: binding.machine_state.revision,
                    until: None,
                })
                .await
                .expect("pause");
            let paused = kept.binding_now(&binding).await;
            let own = kept.written(&started, written_by(member_of(&paused))).await;
            let weighed = kept
                .complete(&paused, started.revision, 0, started.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, own.revision, 0, 1),
                "{store}: a paused binding's started record takes its own write"
            );
            kept.service()
                .resume_attention(crate::types::AttentionResumeRequest {
                    binding_id: paused.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: paused.machine_state.revision,
                })
                .await
                .expect("resume");
            let resumed = kept.binding_now(&paused).await;
            assert_eq!(
                kept.decide(&resumed, &own, 1).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}: nothing is owed after the resume"
            );

            // Replaced while its turn runs.
            let (item, binding) = kept.goal("replaced while its turn runs", None).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let replaced = kept
                .service()
                .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: binding.machine_state.revision,
                    target: session_target(),
                    principal: "operator".to_string(),
                    reason: "the row replaces the binding".to_string(),
                })
                .await
                .expect("reassign")
                .previous;
            assert!(replaced.status.is_terminal());
            let current = kept.item(&started).await;
            let own = kept
                .written(&current, written_by(member_of(&replaced)))
                .await;
            assert_eq!(
                standing(&kept.row(&replaced).await.weighing),
                (Record::Started, started.revision, 0, 1),
                "{store}: a replaced binding's record takes no write"
            );
            let weighed = kept
                .complete(&replaced, started.revision, 0, own.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, started.revision, 0, 1),
                "{store}: and its completion leaves it weighed at its start"
            );
        }
    }

    /// The weighing record as a build without the last member reads it: the
    /// nine members, unknown fields denied, written in the same order.
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WeighingOfNineMembers {
        record: attention_dsl::AttentionWeighingRecord,
        weighed_item_revision: u64,
        bound_claimed_at_utc_ms: u64,
        starts: u64,
        started_claimed_at_utc_ms: u64,
        #[serde(default)]
        incomplete_end_starts: u64,
        #[serde(default)]
        marked_item_revision: u64,
        #[serde(default)]
        started_over_record: attention_dsl::AttentionWeighingRecord,
        #[serde(default)]
        started_over_item_revision: u64,
    }

    /// The stored text of one binding's weighing record.
    fn stored_weighing_text(scene: &Durable, binding: &WorkAttentionBinding) -> String {
        stored_ledger_row(scene, binding).expect("the stored row").5
    }

    /// The stored text of one binding.
    fn stored_binding_text(scene: &Durable, binding: &WorkAttentionBinding) -> String {
        scene
            .raw()
            .query_row(
                "SELECT attention_json FROM workgraph_attention WHERE binding_id = ?1",
                rusqlite::params![binding.binding_id.as_str()],
                |row| row.get(0),
            )
            .expect("the stored binding")
    }

    /// THE MEMBER THAT HOLDS A TURN'S OWN WRITES, AND A BUILD THAT DOES NOT
    /// KNOW IT. The member is stored only while it holds something: on a
    /// started record whose turn's own write the store recorded. Such a
    /// row does not decode in the nine-member form with unknown fields
    /// denied, so a build without the member reads that record as
    /// unreadable, which is closed for the binding: it starts nothing on it
    /// and refuses the marked writes on that one item, as for any record
    /// that does not read. Every other row is byte-equal to the nine-member
    /// form: a record that was never started, a started record before its
    /// turn wrote, and the record after the completion. A stored record
    /// without the member reads as nothing recorded. The stored binding
    /// does not carry the member: its text is the same before the turn,
    /// after the turn's own write and after the completion. The row is of
    /// the durable store alone: the memory store keeps no stored text.
    #[tokio::test]
    async fn attention_weighing_record_with_a_turns_own_writes_and_a_build_that_does_not_know_them()
    {
        use attention_dsl::AttentionWeighingRecord as Record;
        let gate = Utc::now() + Duration::hours(1);
        let byte_equal_in_the_nine_member_form = |text: &str, state: &str| {
            let read = serde_json::from_str::<WeighingOfNineMembers>(text);
            assert!(read.is_ok(), "{state}: {read:?} from {text}");
            assert_eq!(
                serde_json::to_string(&read.expect("the nine-member form")).expect("text"),
                text,
                "{state}: the stored text is the nine-member form's own"
            );
            assert!(
                !text.contains("own_writes_through_item_revision"),
                "{state}"
            );
        };

        let scene = Durable::new(true);
        let (item, binding) = scene.goal("a turn that writes its own item").await;
        let binding_text = stored_binding_text(&scene, &binding);
        assert!(
            !binding_text.contains("own_writes_through_item_revision")
                && !binding_text.contains("weighing_record"),
            "the stored binding carries nothing of the weighing record: {binding_text}"
        );
        byte_equal_in_the_nine_member_form(
            &stored_weighing_text(&scene, &binding),
            "a baselined record",
        );
        let started = scene.start_a_turn(&binding, &item).await;
        let before_the_write = stored_weighing_text(&scene, &binding);
        byte_equal_in_the_nine_member_form(
            &before_the_write,
            "a started record before its turn wrote",
        );
        assert_eq!(
            serde_json::from_str::<AttentionWeighing>(&before_the_write)
                .expect("the record")
                .own_writes_through_item_revision,
            0,
            "a stored record without the member reads as nothing recorded"
        );

        let own = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &started,
            gate,
            written_by(member_of(&binding)),
        )
        .await
        .expect("the turn's own write");
        let with_the_member = stored_weighing_text(&scene, &binding);
        let read = serde_json::from_str::<AttentionWeighing>(&with_the_member).expect("the record");
        assert_eq!(
            (
                read.record,
                read.weighed_item_revision,
                read.own_writes_through_item_revision
            ),
            (Record::Started, started.revision, own.revision),
            "the started record holds the revision its turn's own write made"
        );
        let unknown = serde_json::from_str::<WeighingOfNineMembers>(&with_the_member);
        assert!(
            unknown
                .as_ref()
                .is_err_and(|error| error.to_string().contains("unknown field")),
            "a build without the member does not read the row: {unknown:?}"
        );
        assert_eq!(
            stored_binding_text(&scene, &binding),
            binding_text,
            "the stored binding is as it was after the turn's own write"
        );

        scene
            .complete(&binding, started.revision, 0)
            .expect("the completion");
        assert_eq!(
            stored_binding_text(&scene, &binding),
            binding_text,
            "and after the completion"
        );
        byte_equal_in_the_nine_member_form(
            &stored_weighing_text(&scene, &binding),
            "the record after the completion",
        );
        assert_eq!(
            scene.row(&binding).expect("row").weighing,
            AttentionWeighing {
                record: Record::Weighed,
                weighed_item_revision: own.revision,
                own_writes_through_item_revision: 0,
                ..read
            }
        );

        // What this build does with a row that carries a member it does not
        // know is what a build without the last member does with that one:
        // the record does not read, nothing starts on it, and a marked
        // write on its item is refused naming the binding.
        let (item, binding) = scene
            .goal("a record with a member this build does not know")
            .await;
        let text = stored_weighing_text(&scene, &binding);
        let widened = format!(
            "{},\"a_member_this_build_does_not_know\":1}}",
            text.strip_suffix('}').expect("an object")
        );
        let changed = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = ?1 WHERE binding_id = ?2",
                rusqlite::params![widened, binding.binding_id.as_str()],
            )
            .expect("the record");
        assert_eq!(changed, 1);
        let offered = scene.store.decide_attention_turn_start_at(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
            AttentionTurnStartOffer {
                expected_binding_revision: binding.machine_state.revision,
                projected_item_revision: item.revision,
                offered_starts: 0,
                turn_starts_enabled: true,
                handover_target: TARGET.to_string(),
            },
            Utc::now(),
        );
        assert!(
            !matches!(offered, Ok(AttentionTurnStartDecision::Started { .. })),
            "nothing starts on a record that does not read: {offered:?}"
        );
        let refused = write_item_through(
            scene.store.as_ref(),
            ItemWriteSite::Update,
            &item,
            gate,
            written_by(another_member()),
        )
        .await;
        assert!(
            matches!(
                &refused,
                Err(AttentionMarkedWriteError::MarkNotMade { binding_id: Some(binding_id), .. })
                    if binding_id == binding.binding_id.as_str()
            ),
            "{refused:?}"
        );
        assert_eq!(scene.item_read_again(&item).await, item);
    }

    /// A COMPLETION NEVER LEAVES A RECORD AHEAD OF ITS ITEM. A started record
    /// holds an own write of its turn at a revision its item does not
    /// reach: what a store whose item was put back to an earlier copy
    /// under its ledger shows. The completion is refused, whatever its
    /// caller passes, and writes nothing: the record stays started, with
    /// what the store recorded, for a reconciliation.
    #[tokio::test]
    async fn attention_completion_refuses_own_writes_recorded_past_the_item() {
        for kept in Kept::both().await {
            let store = kept.name();
            let (item, binding) = kept.goal("its item reads behind its record", None).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let record = kept.row(&binding).await.weighing;
            let ahead = AttentionWeighing {
                own_writes_through_item_revision: started.revision + 1,
                ..record
            };
            match &kept {
                Kept::Durable(scene) => store_weighing(scene, &binding, ahead),
                Kept::Memory { store, .. } => {
                    let key = super::attention_key(
                        &binding.work_ref.realm_id,
                        &binding.work_ref.namespace,
                        &binding.binding_id,
                    );
                    store
                        .inner
                        .write()
                        .await
                        .attention_weighing
                        .get_mut(&key)
                        .expect("row")
                        .weighing = ahead;
                }
            }
            let before = kept.row(&binding).await;
            for callers_value in [started.revision, started.revision + 1] {
                let refused = match &kept {
                    Kept::Durable(scene) => {
                        scene.complete_through(&binding, started.revision, 0, callers_value)
                    }
                    Kept::Memory { store, .. } => {
                        store
                            .complete_attention_turn(
                                &binding.work_ref.realm_id,
                                &binding.work_ref.namespace,
                                &binding.binding_id,
                                started.revision,
                                0,
                                callers_value,
                            )
                            .await
                    }
                };
                assert!(
                    matches!(
                        refused,
                        Err(AttentionLedgerError::Refused {
                            act: "the turn completion",
                            ..
                        })
                    ),
                    "{store}: {refused:?}"
                );
            }
            assert_eq!(
                kept.row(&binding).await,
                before,
                "{store}: a refusal writes nothing"
            );
            assert_eq!(
                kept.decide(&binding, &started, 1).await,
                AttentionTurnStartDecision::AlreadyStarted,
                "{store}: the record stays started"
            );
        }
    }

    /// A PAUSE STOPS STARTS; IT DOES NOT MAKE ANOTHER'S WRITE UNOWED. While
    /// a binding is paused, a write by a named writer other than its target
    /// is marked on its record wherever a mark is what owes the turn: on a
    /// started record (with and without an incomplete end on record), on a
    /// record whose start ended incomplete, and on a record that stands at a
    /// revision while an incomplete end stands unacknowledged. The mark
    /// keeps its writer's name, a completion taken while paused keeps it,
    /// nothing starts while the binding is paused, and after the resume the
    /// target is told exactly once: one turn starts, and after it nothing
    /// is owed.
    #[tokio::test]
    async fn attention_anothers_write_under_a_paused_binding_is_marked_and_told_once_after_the_resume()
     {
        use attention_dsl::AttentionWeighingRecord as Record;
        async fn paused(kept: &Kept, binding: &WorkAttentionBinding) -> WorkAttentionBinding {
            let current = kept.binding_now(binding).await;
            kept.service()
                .pause_attention(AttentionPauseRequest {
                    binding_id: current.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: current.machine_state.revision,
                    until: None,
                })
                .await
                .expect("pause");
            kept.binding_now(binding).await
        }
        async fn resumed(kept: &Kept, binding: &WorkAttentionBinding) -> WorkAttentionBinding {
            let current = kept.binding_now(binding).await;
            kept.service()
                .resume_attention(crate::types::AttentionResumeRequest {
                    binding_id: current.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: current.machine_state.revision,
                })
                .await
                .expect("resume");
            kept.binding_now(binding).await
        }
        /// The end every case shares: nothing starts while paused; after
        /// the resume one turn starts under `starts` and, once it
        /// completes having written nothing, nothing more is owed.
        async fn told_once_after_the_resume(
            kept: &Kept,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            starts: u64,
            case: &str,
        ) {
            let store = kept.name();
            assert_eq!(
                kept.decide(binding, item, starts).await,
                AttentionTurnStartDecision::NotActive,
                "{store}, {case}: nothing starts while the binding is paused"
            );
            let binding = resumed(kept, binding).await;
            assert_eq!(
                kept.decide(&binding, item, starts).await,
                AttentionTurnStartDecision::Started { starts: starts + 1 },
                "{store}, {case}: the target is told after the resume"
            );
            kept.complete(&binding, item.revision, starts, item.revision)
                .await;
            assert_eq!(
                kept.decide(&binding, item, starts + 1).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}, {case}: and exactly once"
            );
            assert_eq!(kept.row(&binding).await.marked_by, None, "{store}, {case}");
        }

        for kept in Kept::both().await {
            let store = kept.name();

            // A started record, no incomplete end on record.
            let case = "a started record";
            let (item, binding) = kept.goal("another writes under a paused start", None).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let binding = paused(&kept, &binding).await;
            let foreign = kept.written(&started, written_by(operator())).await;
            let during = kept.row(&binding).await;
            assert_eq!(
                standing(&during.weighing),
                (Record::Started, started.revision, foreign.revision, 1),
                "{store}, {case}: a paused binding's record takes the mark"
            );
            assert_eq!(during.marked_by, Some(operator()), "{store}, {case}");
            let weighed = kept
                .complete(&binding, started.revision, 0, started.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, started.revision, foreign.revision, 1),
                "{store}, {case}: the completion keeps it"
            );
            told_once_after_the_resume(&kept, &binding, &foreign, 1, case).await;

            // A start made under the marker of an incomplete end.
            let case = "a later start under the marker";
            let (item, binding) = kept
                .goal("another writes under a paused later start", None)
                .await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            kept.end(&binding, &incomplete_end(started.revision, 0))
                .await;
            let later = kept.start_for_anothers_write(&binding, &started, 1).await;
            let binding = paused(&kept, &binding).await;
            let foreign = kept.written(&later, written_by(operator())).await;
            let during = kept.row(&binding).await;
            assert_eq!(
                standing(&during.weighing),
                (Record::Started, later.revision, foreign.revision, 2),
                "{store}, {case}: a paused binding's record takes the mark"
            );
            assert_eq!(during.marked_by, Some(operator()), "{store}, {case}");
            let weighed = kept
                .complete(&binding, later.revision, 1, later.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, later.revision, foreign.revision, 2),
                "{store}, {case}: the completion keeps it"
            );
            assert_eq!(weighed.incomplete_end_starts, 1, "{store}, {case}");
            told_once_after_the_resume(&kept, &binding, &foreign, 2, case).await;

            // A record whose start ended incomplete.
            let case = "a record that ended incomplete";
            let (item, binding) = kept
                .goal("another writes under a paused ended record", None)
                .await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            kept.end(&binding, &incomplete_end(started.revision, 0))
                .await;
            let binding = paused(&kept, &binding).await;
            let foreign = kept.written(&started, written_by(operator())).await;
            let during = kept.row(&binding).await;
            assert_eq!(
                standing(&during.weighing),
                (
                    Record::EndedIncomplete,
                    started.revision,
                    foreign.revision,
                    1
                ),
                "{store}, {case}: a paused binding's record takes the mark"
            );
            assert_eq!(during.marked_by, Some(operator()), "{store}, {case}");
            told_once_after_the_resume(&kept, &binding, &foreign, 1, case).await;

            // A record that stands at a revision while the marker stands.
            let case = "a weighed record under the marker";
            let (item, binding) = kept
                .goal("another writes under a paused weighed record", None)
                .await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            kept.end(&binding, &incomplete_end(started.revision, 0))
                .await;
            let later = kept.start_for_anothers_write(&binding, &started, 1).await;
            let weighed = kept
                .complete(&binding, later.revision, 1, later.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, later.revision, 0, 2),
                "{store}, {case}"
            );
            assert_eq!(weighed.incomplete_end_starts, 1, "{store}, {case}");
            let binding = paused(&kept, &binding).await;
            let foreign = kept.written(&later, written_by(operator())).await;
            let during = kept.row(&binding).await;
            assert_eq!(
                standing(&during.weighing),
                (Record::Weighed, later.revision, foreign.revision, 2),
                "{store}, {case}: a paused binding's record takes the mark"
            );
            assert_eq!(during.marked_by, Some(operator()), "{store}, {case}");
            told_once_after_the_resume(&kept, &binding, &foreign, 2, case).await;
        }
    }

    /// A WEIGHED RECORD THAT KEEPS ANOTHER'S MARK, WITH NO INCOMPLETE END ON
    /// RECORD, OWES EXACTLY ONE TURN WHATEVER FOLLOWS. A completion left
    /// the record weighed with a mark past it. A second named write by
    /// another takes the record to never weighed and the stored mark goes:
    /// one turn is owed for both writes, not two. The target's own named
    /// write does not move the record over the mark and changes nothing of
    /// it: the turn is still owed. A reconciliation of the named record is
    /// refused, since the record is neither started nor unresolved nor
    /// ended incomplete, and writes nothing.
    #[tokio::test]
    async fn attention_weighed_record_that_keeps_anothers_mark_owes_one_turn_whatever_follows() {
        use attention_dsl::AttentionWeighingRecord as Record;
        /// A record weighed at its start with the operator's mark past it,
        /// and the item as the operator's write left it.
        async fn weighed_with_a_kept_mark(
            kept: &Kept,
            title: &str,
        ) -> (WorkItem, WorkAttentionBinding) {
            let (item, binding) = kept.goal(title, None).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            let foreign = kept.written(&started, written_by(operator())).await;
            let weighed = kept
                .complete(&binding, started.revision, 0, started.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, started.revision, foreign.revision, 1)
            );
            assert_eq!(weighed.incomplete_end_starts, 0);
            (foreign, binding)
        }
        async fn one_turn_and_no_more(
            kept: &Kept,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            case: &str,
        ) {
            let store = kept.name();
            assert_eq!(
                kept.decide(binding, item, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{store}, {case}: one turn is owed"
            );
            let weighed = kept
                .complete(binding, item.revision, 1, item.revision)
                .await;
            assert_eq!(
                standing(&weighed),
                (Record::Weighed, item.revision, 0, 2),
                "{store}, {case}"
            );
            assert_eq!(
                kept.decide(binding, item, 2).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}, {case}: and not two"
            );
        }

        for kept in Kept::both().await {
            let store = kept.name();

            // A second named write by another.
            let case = "a second write by another";
            let (item, binding) = weighed_with_a_kept_mark(&kept, case).await;
            let second = kept.written(&item, written_by(another_member())).await;
            let row = kept.row(&binding).await;
            assert_eq!(
                standing(&row.weighing),
                (Record::NeverWeighed, 0, 0, 1),
                "{store}, {case}: never weighed, and the stored mark goes"
            );
            assert_eq!(row.marked_by, None, "{store}, {case}");
            one_turn_and_no_more(&kept, &binding, &second, case).await;

            // The target's own named write.
            let case = "the target's own write";
            let (item, binding) = weighed_with_a_kept_mark(&kept, case).await;
            let before = kept.row(&binding).await;
            let own = kept.written(&item, written_by(member_of(&binding))).await;
            assert_eq!(
                kept.row(&binding).await,
                before,
                "{store}, {case}: the record is not moved over another's mark"
            );
            one_turn_and_no_more(&kept, &binding, &own, case).await;

            // A reconciliation of the named record.
            let case = "a reconciliation";
            let (item, binding) = weighed_with_a_kept_mark(&kept, case).await;
            let before = kept.row(&binding).await;
            let act = reconciliation(&binding, &item, 1);
            let refused = match &kept {
                Kept::Durable(scene) => reconcile(scene, &binding, &act),
                Kept::Memory { store, .. } => {
                    store
                        .reconcile_attention_weighing(
                            &binding.work_ref.realm_id,
                            &binding.work_ref.namespace,
                            &binding.binding_id,
                            &act,
                        )
                        .await
                }
            };
            assert!(
                refused
                    .as_ref()
                    .is_err_and(machine_refused_through_the_store),
                "{store}, {case}: {refused:?}"
            );
            assert_eq!(
                kept.row(&binding).await,
                before,
                "{store}, {case}: a refusal writes nothing"
            );
            one_turn_and_no_more(&kept, &binding, &item, case).await;
        }
    }

    /// A CLAIM THAT MOVES UNDER A STARTED TURN SETTLES NOTHING OF ITS START.
    /// The target holds the item's claim and its turn is started under it.
    /// Another member releases the item and claims it in its own key: the
    /// started record takes the mark of that member's write, a start entry
    /// answers that the claim is lost, and the record is left exactly as it
    /// was: the claim says only that nothing is handed over again. How the
    /// start ends is a fact of its run and asks no claim: the end of a run
    /// that did not complete is taken while the other member holds the
    /// claim, the record reads "ended incomplete" with that start's marker,
    /// and the other member's mark is kept with its name. Once the target
    /// holds a claim again exactly one turn is owed, for the marked write.
    #[tokio::test]
    async fn attention_claim_that_moved_under_a_started_turn_does_not_settle_its_start() {
        use attention_dsl::AttentionWeighingRecord as Record;

        async fn claimed_by(kept: &Kept, item: &WorkItem, owner: WorkOwner) -> WorkItem {
            kept.service()
                .claim(ClaimWorkItemRequest {
                    id: item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                    owner,
                    lease_seconds: Some(3600),
                    lease_expires_at: None,
                })
                .await
                .expect("claim")
        }
        async fn released(kept: &Kept, item: &WorkItem) -> WorkItem {
            kept.service()
                .release(ReleaseWorkItemRequest {
                    id: item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: item.revision,
                })
                .await
                .expect("release")
        }

        for kept in Kept::both().await {
            let store = kept.name();
            let (item, binding) = kept.goal("its claim moves under its turn", None).await;
            let target = WorkOwner::new(binding.target.owner_key().expect("target key"));

            // The target holds the claim; another's write starts its turn,
            // bound to that claim.
            let item = claimed_by(&kept, &item, target.clone()).await;
            let started = kept.start_for_anothers_write(&binding, &item, 0).await;
            assert_ne!(
                kept.row(&binding).await.weighing.bound_claimed_at_utc_ms,
                0,
                "{store}: the record is bound to the target's claim"
            );

            // Another member releases the item and claims it in its own key.
            let free = released(&kept, &started).await;
            let moved = write_item_through(
                kept.store(),
                ItemWriteSite::Claim,
                &free,
                Utc::now(),
                written_by(another_member()),
            )
            .await;
            assert!(
                moved.is_ok(),
                "{store}: the other member's claim: {moved:?}"
            );
            let moved = moved.expect("the other member's claim");
            let during = kept.row(&binding).await;
            assert_eq!(
                standing(&during.weighing),
                (Record::Started, started.revision, moved.revision, 1),
                "{store}: the started record takes the mark of the other member's claim"
            );
            assert_eq!(during.marked_by, Some(another_member()), "{store}");
            assert_eq!(
                kept.decide(&binding, &moved, 1).await,
                AttentionTurnStartDecision::ClaimLost,
                "{store}: nothing is handed over again"
            );
            assert_eq!(
                kept.row(&binding).await,
                during,
                "{store}: and the moved claim settles nothing of the start"
            );

            // The run ended without completing after a request was staged:
            // the end is taken while the other member holds the claim.
            let ended = kept
                .end(&binding, &incomplete_end(started.revision, 0))
                .await;
            assert_eq!(
                standing(&ended),
                (Record::EndedIncomplete, started.revision, moved.revision, 1),
                "{store}: the end asks no claim, and the other member's mark is kept"
            );
            assert_eq!(ended.incomplete_end_starts, 1, "{store}");
            assert_eq!(
                kept.row(&binding).await.marked_by,
                Some(another_member()),
                "{store}"
            );
            assert_eq!(
                kept.decide(&binding, &moved, 1).await,
                AttentionTurnStartDecision::ClaimLost,
                "{store}: still nothing starts while the claim is another's"
            );

            // The target holds a claim again: one turn, for the marked write.
            let free = released(&kept, &moved).await;
            let reclaimed = claimed_by(&kept, &free, target).await;
            assert_eq!(
                kept.decide(&binding, &reclaimed, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{store}: one turn is owed for the other member's write"
            );
            kept.complete(&binding, reclaimed.revision, 1, reclaimed.revision)
                .await;
            assert_eq!(
                kept.decide(&binding, &reclaimed, 2).await,
                AttentionTurnStartDecision::UpToDate,
                "{store}: and exactly one"
            );
        }
    }

    /// The last public event of `kept`'s store, as the store recorded it.
    async fn last_recorded_event(kept: &Kept) -> crate::WorkGraphEventRecord {
        kept.store()
            .attributed()
            .expect("the store records who wrote an event")
            .list_public_event_records(crate::WorkGraphEventFilter::default())
            .await
            .expect("the recorded events")
            .pop()
            .expect("an event")
    }

    /// A marked write names the writer of its mark as the actor of every
    /// event it appends: a member by its own key, the host operator by the
    /// key of its principal. A mark that names nobody, and a write that
    /// carries no mark, are recorded for the caller of the store view the
    /// write is made through, as an unmarked write always is; through the
    /// store itself they are nobody's. An operator's principal that is no
    /// valid owner key is recorded as nobody's, and the write is made.
    #[tokio::test]
    async fn attention_marked_write_names_its_marks_writer_as_the_events_actor() {
        let member = WorkOwnerKey::agent("another-writer").expect("owner key");
        let viewer = WorkOwnerKey::agent("the-views-caller").expect("owner key");
        let principal = "the-host-operator";
        assert!(
            WorkOwnerKey::principal(String::new()).is_err(),
            "an empty principal is no owner key"
        );
        for kept in Kept::both().await {
            let (item, _binding) = kept.goal("the actor of a marked write", None).await;
            let view = kept
                .store()
                .attributed()
                .expect("the store has views")
                .for_actor(viewer.clone());

            let item = kept.written(&item, written_by(another_member())).await;
            assert_eq!(
                last_recorded_event(&kept).await.actor,
                Some(member.clone()),
                "{}: a mark that names a member, through the store itself",
                kept.name()
            );

            let item = kept
                .written(
                    &item,
                    written_by(AttentionWriter::HostOperator {
                        principal: principal.to_string(),
                    }),
                )
                .await;
            assert_eq!(
                last_recorded_event(&kept).await.actor,
                Some(WorkOwnerKey::principal(principal).expect("principal key")),
                "{}: a mark that names the host operator",
                kept.name()
            );

            let item = write_item_through(
                view.as_ref(),
                ItemWriteSite::Update,
                &item,
                Utc::now(),
                written_by(another_member()),
            )
            .await
            .expect("the marked write through the view");
            assert_eq!(
                last_recorded_event(&kept).await.actor,
                Some(member.clone()),
                "{}: the mark's writer, not the caller of the view",
                kept.name()
            );

            let item = write_item_through(
                view.as_ref(),
                ItemWriteSite::Update,
                &item,
                Utc::now(),
                written_by_nobody_named(),
            )
            .await
            .expect("the write whose mark names nobody, through the view");
            assert_eq!(
                last_recorded_event(&kept).await.actor,
                Some(viewer.clone()),
                "{}: a mark that names nobody is the view's caller's",
                kept.name()
            );

            let (next, event) = renamed(&item);
            let item = view
                .update_item_cas(next, item.revision, event)
                .await
                .expect("the unmarked write through the view");
            assert_eq!(
                last_recorded_event(&kept).await.actor,
                Some(viewer.clone()),
                "{}: an unmarked write is the view's caller's",
                kept.name()
            );

            let item = kept.written(&item, written_by_nobody_named()).await;
            assert_eq!(
                last_recorded_event(&kept).await.actor,
                None,
                "{}: nobody named, through the store itself",
                kept.name()
            );

            let item = kept
                .written(
                    &item,
                    written_by(AttentionWriter::HostOperator {
                        principal: String::new(),
                    }),
                )
                .await;
            assert_eq!(
                last_recorded_event(&kept).await.actor,
                None,
                "{}: a principal that is no owner key is nobody's, and the write is made",
                kept.name()
            );
            assert_eq!(kept.item(&item).await.revision, item.revision);
        }
    }

    /// A claim or a readiness observation that refreshes the item first
    /// appends two events in one call; both name the mark's writer.
    #[tokio::test]
    async fn attention_marked_write_of_two_revisions_names_its_writer_on_both_events() {
        let member = WorkOwnerKey::agent("another-writer").expect("owner key");
        let gate = Utc::now() + Duration::hours(1);
        for kept in Kept::both().await {
            for site in [ItemWriteSite::Readiness, ItemWriteSite::Claim] {
                let (item, _binding) = kept
                    .goal("two events of one marked write", Some(gate))
                    .await;
                let written = kept
                    .written_over_a_stale_blocker_count(
                        site,
                        &item,
                        gate,
                        written_by(another_member()),
                    )
                    .await;
                let mut recorded = kept
                    .store()
                    .attributed()
                    .expect("the store records who wrote an event")
                    .list_public_event_records(crate::WorkGraphEventFilter::default())
                    .await
                    .expect("the recorded events");
                let step = recorded.pop().expect("the step's event");
                let refresh = recorded.pop().expect("the refresh's event");
                assert_eq!(
                    step.event.item_id.as_ref(),
                    Some(&written.id),
                    "{}, {site:?}: the step's event is the item's",
                    kept.name()
                );
                assert_eq!(
                    refresh.event.item_id.as_ref(),
                    Some(&written.id),
                    "{}, {site:?}: the refresh's event is the item's",
                    kept.name()
                );
                assert_eq!(
                    (refresh.actor, step.actor),
                    (Some(member.clone()), Some(member.clone())),
                    "{}, {site:?}: both events name the mark's writer",
                    kept.name()
                );
            }
        }
    }

    /// The host operator's actor is a key of the kind Principal, so it is
    /// never a member's own key, whatever the two are called: a member's
    /// feed without its own events keeps the operator's event, and the
    /// operator's keeps the member's.
    #[tokio::test]
    async fn attention_operators_event_is_never_a_members_own() {
        let name = "one-name-two-kinds";
        let member = WorkOwnerKey::agent(name).expect("member key");
        let operator = WorkOwnerKey::principal(name).expect("principal key");
        assert_ne!(member, operator);
        for kept in Kept::both().await {
            let (item, _binding) = kept.goal("whose event is whose", None).await;
            let item = kept
                .written(
                    &item,
                    written_by(AttentionWriter::HostOperator {
                        principal: name.to_string(),
                    }),
                )
                .await;
            let operators = last_recorded_event(&kept).await;
            kept.written(&item, written_by(AttentionWriter::Member(member.clone())))
                .await;
            let members = last_recorded_event(&kept).await;
            assert_eq!(
                (operators.actor.clone(), members.actor.clone()),
                (Some(operator.clone()), Some(member.clone())),
                "{}: each event names its writer",
                kept.name()
            );
            for (caller, own, others) in [
                (member.clone(), &members, &operators),
                (operator.clone(), &operators, &members),
            ] {
                let page = kept
                    .service()
                    .for_caller(caller.clone())
                    .await
                    .expect("the service bound to the caller")
                    .events_page_in_feed(
                        crate::WorkGraphEventFilter::default(),
                        &crate::WorkGraphFeedFilter::default().excluding_own(true),
                    )
                    .await
                    .expect("the feed without the caller's own events");
                let kept_seqs: Vec<Option<i64>> =
                    page.events.iter().map(|record| record.event.seq).collect();
                assert!(
                    !kept_seqs.contains(&own.event.seq),
                    "{}: {caller:?} does not read its own event",
                    kept.name()
                );
                assert!(
                    kept_seqs.contains(&others.event.seq),
                    "{}: {caller:?} reads the other's event",
                    kept.name()
                );
            }
        }
    }

    /// A store view made for a caller is the same store to the ledger: a
    /// marked write through the view marks exactly as the same write through
    /// the store it was made from, because the view holds the store's own
    /// continuity witness. The row reads the mark itself: the binding's turn
    /// is started first, so another's named write is kept on the record as
    /// its marked revision with the writer's name beside it, whatever the
    /// record read before the turn.
    #[tokio::test]
    async fn attention_marked_write_through_a_callers_view_marks_as_through_the_store() {
        let viewer = WorkOwnerKey::agent("the-views-caller").expect("owner key");
        let writer =
            AttentionWriter::Member(WorkOwnerKey::agent("a-writer-through-a-view").expect("key"));
        for kept in Kept::both().await {
            let view = kept
                .store()
                .attributed()
                .expect("the store has views")
                .for_actor(viewer.clone());
            let mut marks = Vec::new();
            for through_the_view in [true, false] {
                let (item, binding) = kept.goal("a mark through a view or the store", None).await;
                // A turn of the binding is outstanding.
                let item = kept.start_for_anothers_write(&binding, &item, 0).await;
                let written = if through_the_view {
                    write_item_through(
                        view.as_ref(),
                        ItemWriteSite::Update,
                        &item,
                        Utc::now(),
                        written_by(writer.clone()),
                    )
                    .await
                    .expect("the marked write through the view")
                } else {
                    kept.written(&item, written_by(writer.clone())).await
                };
                assert_eq!(written.revision, item.revision + 1);
                let row = kept.row(&binding).await;
                assert_eq!(
                    (row.weighing.marked_item_revision, row.marked_by.clone()),
                    (written.revision, Some(writer.clone())),
                    "{}, through the view {through_the_view}: the write is marked on the \
                     started record at its revision, with its writer's name",
                    kept.name()
                );
                marks.push((
                    row.weighing.record,
                    row.weighing.marked_item_revision - item.revision,
                    row.marked_by,
                ));
            }
            assert_eq!(
                marks[0],
                marks[1],
                "{}: the view's write leaves the record as the store's write leaves it",
                kept.name()
            );
        }
    }

    /// One marked write, three parties: the writer the host's mark names,
    /// the owner the claim names, and the member the write later wakes (the
    /// binding's target, whose record the write marks). Only the writer is
    /// the event's actor: the feed without one's own events leaves the event
    /// out for the writer and keeps it for the claim's owner and for the
    /// woken member.
    #[tokio::test]
    async fn attention_marked_claim_is_its_writers_own_not_its_owners_nor_the_woken_members() {
        let writer = WorkOwnerKey::agent("the-authenticated-writer").expect("owner key");
        let owner = WorkOwnerKey::agent("the-claims-owner").expect("owner key");
        for kept in Kept::both().await {
            let (item, binding) = kept.goal("three parties of one marked write", None).await;
            let woken = binding.target.owner_key().expect("target key");
            assert!(woken != writer && woken != owner && writer != owner);
            let claimed = kept
                .store()
                .claim_item_atomically_written_by(
                    &item.realm_id,
                    &item.namespace,
                    ClaimWorkItemRequest {
                        id: item.id.clone(),
                        realm_id: None,
                        namespace: None,
                        expected_revision: item.revision,
                        owner: WorkOwner::new(owner.clone()),
                        lease_seconds: Some(3600),
                        lease_expires_at: None,
                    },
                    Utc::now(),
                    written_by(AttentionWriter::Member(writer.clone())),
                )
                .await
                .expect("the marked claim")
                .expect("the claim is admitted");
            let event = last_recorded_event(&kept).await;
            assert_eq!(
                event.actor,
                Some(writer.clone()),
                "{}: the claim's event names the writer, not the owner it names",
                kept.name()
            );
            let row = kept.row(&binding).await;
            assert_eq!(
                standing(&row.weighing).0,
                attention_dsl::AttentionWeighingRecord::NeverWeighed,
                "{}: the write of revision {} is marked on the target's record: that member is owed a turn",
                kept.name(),
                claimed.revision
            );
            for (caller, reads_it) in [(&writer, false), (&owner, true), (&woken, true)] {
                let page = kept
                    .service()
                    .for_caller(caller.clone())
                    .await
                    .expect("the service bound to the caller")
                    .events_page_in_feed(
                        crate::WorkGraphEventFilter::default(),
                        &crate::WorkGraphFeedFilter::default().excluding_own(true),
                    )
                    .await
                    .expect("the feed without the caller's own events");
                let read = page
                    .events
                    .iter()
                    .any(|record| record.event.seq == event.event.seq);
                assert_eq!(
                    read,
                    reads_it,
                    "{}: {caller:?} and the claim's event",
                    kept.name()
                );
            }
        }
    }

    /// An event recorded as nobody's stays in every reader's feed, with or
    /// without the reader's own events: the event of a mark whose operator
    /// principal is no owner key, and the event of a mark that names nobody
    /// through the store itself.
    #[tokio::test]
    async fn attention_marked_write_recorded_as_nobodys_stays_in_every_feed() {
        let reader = WorkOwnerKey::agent("a-reader").expect("owner key");
        for kept in Kept::both().await {
            let (item, _binding) = kept.goal("nobody's events", None).await;
            let item = kept
                .written(
                    &item,
                    written_by(AttentionWriter::HostOperator {
                        principal: String::new(),
                    }),
                )
                .await;
            let refused_principal = last_recorded_event(&kept).await;
            kept.written(&item, written_by_nobody_named()).await;
            let nobody_named = last_recorded_event(&kept).await;
            assert_eq!(
                (refused_principal.actor.clone(), nobody_named.actor.clone()),
                (None, None),
                "{}: both events are nobody's",
                kept.name()
            );
            for exclude_own in [true, false] {
                let page = kept
                    .service()
                    .for_caller(reader.clone())
                    .await
                    .expect("the service bound to the reader")
                    .events_page_in_feed(
                        crate::WorkGraphEventFilter::default(),
                        &crate::WorkGraphFeedFilter::default().excluding_own(exclude_own),
                    )
                    .await
                    .expect("the feed");
                for event in [&refused_principal, &nobody_named] {
                    assert!(
                        page.events
                            .iter()
                            .any(|record| record.event.seq == event.event.seq),
                        "{}: an event that is nobody's is read, exclude_own {exclude_own}",
                        kept.name()
                    );
                }
            }
        }
    }

    // A MEMBER BOUND BY ITS SESSION. A pursue binding can name a member's
    // session while the member writes under its own key. The key of a
    // session is never a member's key, so the store learns from the host,
    // with the write's mark, which sessions are the named writer's own.

    /// The member whose session the rows' bindings name, as a host names
    /// it: by a key that is not the session's.
    fn member_bound_by_its_session() -> WorkOwnerKey {
        WorkOwnerKey::agent("the-member-of-the-session").expect("owner key")
    }

    /// The session a binding names, as an owner key.
    fn session_of(binding: &WorkAttentionBinding) -> WorkOwnerKey {
        let key = binding.target.owner_key().expect("the target's key");
        assert_eq!(
            key.kind,
            super::WorkOwnerKind::Session,
            "the rows' bindings name a session"
        );
        key
    }

    /// What an item write by that member carries when the host says that
    /// the binding's session is the member's own.
    fn written_by_the_member_of_the_session(
        binding: &WorkAttentionBinding,
    ) -> AttentionItemWriteMark {
        written_by(AttentionWriter::Member(member_bound_by_its_session()))
            .with_the_writers_sessions([session_of(binding)])
    }

    /// A member's own write is its own when the host says the binding's
    /// session is that member's: the record moves with the write, nothing
    /// is marked and no turn is owed, outside a turn and inside one. The
    /// event names the member, not the session.
    #[tokio::test]
    async fn attention_write_of_a_member_bound_by_its_session_is_its_own_by_the_hosts_fact() {
        use attention_dsl::AttentionWeighingRecord as Record;
        let member = member_bound_by_its_session();
        for kept in Kept::both().await {
            let (item, binding) = kept.goal("a member bound by its session", None).await;
            assert_ne!(session_of(&binding), member);

            // Outside any turn.
            let written = kept
                .written(&item, written_by_the_member_of_the_session(&binding))
                .await;
            assert_eq!(
                standing(&kept.row(&binding).await.weighing),
                (Record::Baselined, written.revision, 0, 0),
                "{}: the member's own write moves its record and marks nothing",
                kept.name()
            );
            assert_eq!(
                kept.decide(&binding, &written, 0).await,
                AttentionTurnStartDecision::UpToDate,
                "{}: its own write owes it no turn",
                kept.name()
            );
            assert_eq!(
                last_recorded_event(&kept).await.actor,
                Some(member.clone()),
                "{}: the event names the member",
                kept.name()
            );

            // Inside its own started turn.
            let by_another = kept.written(&written, written_by(another_member())).await;
            assert_eq!(
                kept.decide(&binding, &by_another, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 }
            );
            let own = kept
                .written(&by_another, written_by_the_member_of_the_session(&binding))
                .await;
            assert_eq!(
                kept.row(&binding)
                    .await
                    .weighing
                    .own_writes_through_item_revision,
                own.revision,
                "{}: the write is recorded as the turn's own",
                kept.name()
            );
            kept.complete(&binding, by_another.revision, 0, 0).await;
            assert_eq!(
                kept.decide(&binding, &own, 1).await,
                AttentionTurnStartDecision::UpToDate,
                "{}: the turn's own write owes no further turn",
                kept.name()
            );
        }
    }

    /// Where the host does not say that the binding's session is the
    /// writer's, the write is another's: the record is marked and owes one
    /// turn, exactly as a write by any other named member. That holds for a
    /// mark with no session at all and for a mark whose sessions do not
    /// hold the binding's.
    #[tokio::test]
    async fn attention_write_of_a_member_the_host_cannot_tie_to_the_session_is_anothers() {
        use attention_dsl::AttentionWeighingRecord as Record;
        let member = member_bound_by_its_session();
        for kept in Kept::both().await {
            for (case, sessions) in [
                ("the host names no session of the writer", Vec::new()),
                (
                    "the host names another session of the writer",
                    vec![
                        WorkOwnerKey::session("another-session-of-the-member")
                            .expect("session key"),
                    ],
                ),
            ] {
                let (item, binding) = kept
                    .goal("a session nobody can tie to the writer", None)
                    .await;
                let written = kept
                    .written(
                        &item,
                        written_by(AttentionWriter::Member(member.clone()))
                            .with_the_writers_sessions(sessions),
                    )
                    .await;
                assert_eq!(
                    standing(&kept.row(&binding).await.weighing).0,
                    Record::NeverWeighed,
                    "{}, {case}: the write is another's for the record",
                    kept.name()
                );
                assert_eq!(
                    kept.decide(&binding, &written, 0).await,
                    AttentionTurnStartDecision::Started { starts: 1 },
                    "{}, {case}: and owes one turn",
                    kept.name()
                );
                kept.complete(&binding, written.revision, 0, 0).await;
                assert_eq!(
                    kept.decide(&binding, &written, 1).await,
                    AttentionTurnStartDecision::UpToDate,
                    "{}, {case}: and no second",
                    kept.name()
                );
            }
        }
    }

    /// The host's facts that answer which sessions are a writer's own: the
    /// session the call was made in, and each session target of the item's
    /// bindings that the host's resolver answers with the writer's own
    /// key. A session the resolver answers with another member, or with
    /// nobody, is not the writer's; with no resolver only the call's
    /// session is; a resolver that fails fails the answer.
    #[tokio::test]
    async fn attention_writers_sessions_are_the_calls_and_those_the_host_ties_to_the_writer() {
        struct Resolver {
            known: Vec<(meerkat_core::SessionId, WorkOwnerKey)>,
            fails: bool,
        }
        #[async_trait::async_trait]
        impl crate::service::AttentionTargetRealmResolver for Resolver {
            async fn member_owner_key_for_session(
                &self,
                session_id: &meerkat_core::SessionId,
            ) -> Result<Option<WorkOwnerKey>, WorkGraphError> {
                if self.fails {
                    return Err(WorkGraphError::Store("the host cannot answer".to_string()));
                }
                Ok(self
                    .known
                    .iter()
                    .find(|(known, _)| known == session_id)
                    .map(|(_, member)| member.clone()))
            }
        }
        fn session_id_of(binding: &WorkAttentionBinding) -> meerkat_core::SessionId {
            let session_id = match &binding.target {
                crate::types::WorkAttentionTarget::Session { session_id } => {
                    Some(session_id.clone())
                }
                crate::types::WorkAttentionTarget::LoweredOwner { .. } => None,
            };
            session_id.expect("the rows' bindings name a session")
        }

        let writer = member_bound_by_its_session();
        let another = WorkOwnerKey::agent("another-member-of-the-host").expect("owner key");
        let [kept, _] = Kept::both().await;
        let (_, the_writers) = kept.goal("a session of the writer", None).await;
        let (_, anothers) = kept.goal("a session of another member", None).await;
        let (_, nobodys) = kept.goal("a session the host knows nobody for", None).await;
        let (_, the_calls) = kept.goal("the session the call is made in", None).await;
        let bindings = [the_writers.clone(), anothers.clone(), nobodys.clone()];
        let resolver = Resolver {
            known: vec![
                (session_id_of(&the_writers), writer.clone()),
                (session_id_of(&anothers), another),
            ],
            fails: false,
        };
        let call_session = session_id_of(&the_calls);

        assert_eq!(
            super::the_writers_sessions(Some(&resolver), &writer, Some(&call_session), &bindings)
                .await
                .expect("the host's answer"),
            vec![session_of(&the_calls), session_of(&the_writers)],
            "the call's session and the one the resolver ties to the writer"
        );
        assert_eq!(
            super::the_writers_sessions(Some(&resolver), &writer, None, &bindings)
                .await
                .expect("the host's answer"),
            vec![session_of(&the_writers)],
            "a call tied to no session"
        );
        assert_eq!(
            super::the_writers_sessions(None, &writer, Some(&call_session), &bindings)
                .await
                .expect("the host's answer"),
            vec![session_of(&the_calls)],
            "a host with no resolver says it of the call's session only"
        );
        assert_eq!(
            super::the_writers_sessions(None, &writer, None, &bindings)
                .await
                .expect("the host's answer"),
            Vec::<WorkOwnerKey>::new(),
            "a host that can say nothing names no session"
        );
        let failing = Resolver {
            known: Vec::new(),
            fails: true,
        };
        assert!(
            super::the_writers_sessions(Some(&failing), &writer, None, &bindings)
                .await
                .is_err(),
            "a resolver that fails fails the answer"
        );
    }
}
