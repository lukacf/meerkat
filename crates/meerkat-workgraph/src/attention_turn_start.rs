//! How an owed attention turn is started, and how its end is recorded.
//!
//! This is the caller of the attention weighing ledger
//! (`store::attention_weighing`). Given a binding and its item it asks the
//! store for the decision, and the store asks `WorkAttentionLifecycleMachine`.
//! The decision and the record of a start are one write of the store, so when
//! the answer is a committed start the record exists before this module hands
//! the turn to whoever runs it. A crash, or a hand-over that fails without
//! saying whether the turn was taken, leaves a record at "started": the next
//! call reads it and starts nothing. On every other answer nothing is handed
//! over and the answer goes back to the caller. Nothing here retries and
//! nothing falls back to a decision made in memory.
//!
//! One thing is taken back. When the admission that was to take the turn
//! answers, in the hand-over's own call, that it did not take it, the attempt
//! started nothing: the store withdraws exactly that start and the turn is
//! owed again under the next count. Only that typed refusal sends a
//! withdrawal. An error, a timeout and a crash say nothing of the kind.
//!
//! One thing is done twice. A start that is outstanding may never have
//! reached whoever was to run it. Whether the same attempt may be handed
//! over a second time is the machine's answer to its own ask
//! (`hand_over_attention_turn_again`): it is given the attempt's count, the
//! target the caller would hand it to now, what the caller states about
//! that target's de-duplication and the host's switch, and only its one
//! verdict "hand over again" reaches the hand-over. No start is recorded
//! for it and nothing is taken back after it.
//!
//! The same ask answers for a run that carries a started turn and is about
//! to be resumed (`resumed_attention_turn`): the run goes on only while its
//! turn is the record's outstanding start for the target that resumes it,
//! it is superseded when a trusted record is no longer started at its
//! count, and it is held on every other answer.
//!
//! The module decides nothing and keeps nothing: the machine's typed verdict
//! is the only reason a turn is handed over, and what a later call needs (the
//! record, its count, the claim it was started under) is in the ledger. The
//! host's switch for starting attention turns is handed to the machine as the
//! caller read it; the machine answers "opted out" while it is off, and this
//! module reads nothing from it.
//!
//! An attempt has one identity from the record of its start to its last
//! disposition, `AttentionTurnAttempt`: the binding and the count of starts
//! the record held after the start. The one value that leaves a call is the
//! `StartedAttentionTurn`: that identity and the item revision the turn was
//! started at, which fences its completion. Whoever runs the turn carries it
//! to the completion, where it names the one start that completion may
//! complete. It has a durable form with a version of its own
//! (`StartedAttentionTurn::carrier`), so a process that did not start the turn
//! can record its end; rebuilding those values from the record instead would
//! let the completion of an earlier start complete a later one.
//!
//! A turn that works on its item writes it. The end of the turn leaves the
//! record weighed at the revision the turn's own writes left the item at,
//! so that the turn's own write owes no turn. That revision is the
//! store's: it records it inside each write that names the binding's
//! target as its writer, and this module says nothing of it.
//!
//! The unweighed mark is not a step of the start. The machine calls a record
//! owed from the item's revision alone, and takes a mark only where it
//! already does, so a mark in the start would decide nothing and the start
//! writes none. The mark is the producer's: it is made where the notice of
//! a commit is taken, with the writer the commit's origin names or with
//! none, and never with a writer a caller hands in. This module holds the
//! seam the mark goes through (`mark_unweighed`) and no public entry for
//! it. A write's own part in the ledger is not told here at all: the store
//! records it inside the write (`WorkGraphStore::update_item_cas_written_by`
//! and its siblings).
//!
//! The start (`start_owed_attention_turn`) is crate-private: the one public
//! entry that calls it is the producer's. Public here is what a host needs
//! around it: the hand-over it implements, the outcome it is answered, the
//! started turn with its carrier and its place on a turn's overlay, and
//! `WorkGraphService::complete_attention_turn`.

#[cfg(not(target_arch = "wasm32"))]
use crate::store::WeighingClock;
use async_trait::async_trait;
use serde::Deserialize as _;

use crate::WorkGraphError;
use crate::attention_weighing_view::AttentionTurnStarts;
use crate::machines::work_attention_lifecycle::{
    AttentionAttemptVerdict, AttentionHandoverDeduplication, AttentionRunTerminal,
    AttentionWeighingRecord,
};
use crate::service::WorkGraphService;
use crate::store::MemoryWorkGraphStore;
#[cfg(not(target_arch = "wasm32"))]
use crate::store::SqliteWorkGraphStore;
use crate::store::WorkGraphStore;
use crate::store::{
    AttentionAttemptAsk, AttentionAttemptReading, AttentionLedgerError, AttentionLedgerRow,
    AttentionTurnEnd, AttentionTurnStartDecision, AttentionTurnStartOffer, AttentionWeighing,
    AttentionWriteAttribution,
};
use crate::types::{WorkAttentionBinding, WorkAttentionBindingId, WorkItem, WorkNamespace};

/// A store's weighing ledger as this module reaches it. Each implementation
/// forwards to the store's own calls and adds nothing: the memory store reads
/// its clock under its lock, the durable store is handed the clock as the
/// call is made.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub(crate) trait AttentionWeighingLedger {
    /// The machine's answer to the host's switch for the binding. It is the
    /// one ask that needs no ledger: it reads the binding and writes
    /// nothing.
    async fn turn_starts(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        turn_starts_enabled: bool,
    ) -> Result<AttentionTurnStarts, AttentionLedgerError>;

    /// The binding's ledger row as it is stored, `None` when it has none.
    async fn ledger_row(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<AttentionLedgerRow>, AttentionLedgerError>;

    /// The unweighed mark of the binding's record. `written_by` is what is
    /// known of who made the write the mark is sent for, as the store's
    /// typed value: it is built from the origin of the commit and from
    /// nothing a caller outside this crate supplies.
    async fn mark_unweighed(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
        written_by: AttentionWriteAttribution,
    ) -> Result<AttentionWeighing, AttentionLedgerError>;

    /// The decision, and with `Started` the committed record of the start.
    async fn decide_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        offer: AttentionTurnStartOffer,
    ) -> Result<AttentionTurnStartDecision, AttentionLedgerError>;

    /// The completion of the start that was offered under `offered_starts`
    /// at `item_revision`. The record is left weighed at the revision the
    /// store recorded for the turn's own writes. The store's entry keeps
    /// `weighed_through_item_revision` in its signature and does not read
    /// it.
    async fn complete_turn(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
        weighed_through_item_revision: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError>;

    /// The withdrawal of the start that was offered under `offered_starts`
    /// at `item_revision`.
    async fn withdraw_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError>;

    /// The end of the run of the start `end` names, as raw facts: the
    /// machine decides what they mean.
    async fn record_turn_ended(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        end: &AttentionTurnEnd,
    ) -> Result<AttentionWeighing, AttentionLedgerError>;

    /// The machine's answer whether the attempt `ask` names may be handed
    /// over again, with the record it was given for. It writes nothing to
    /// the ledger.
    async fn classify_attempt(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        ask: AttentionAttemptAsk,
    ) -> Result<AttentionAttemptReading, AttentionLedgerError>;
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AttentionWeighingLedger for MemoryWorkGraphStore {
    async fn turn_starts(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        turn_starts_enabled: bool,
    ) -> Result<AttentionTurnStarts, AttentionLedgerError> {
        let reading = WorkGraphStore::read_attention_weighing(
            self,
            realm_id,
            namespace,
            binding_id,
            turn_starts_enabled,
        )
        .await?;
        Ok(reading.turn_starts)
    }

    /// The memory store's read does not tell a store with no ledger from a
    /// binding with no row. The decision that follows it does.
    async fn ledger_row(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<AttentionLedgerRow>, AttentionLedgerError> {
        Ok(self
            .attention_ledger_row(realm_id, namespace, binding_id)
            .await)
    }

    async fn decide_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        offer: AttentionTurnStartOffer,
    ) -> Result<AttentionTurnStartDecision, AttentionLedgerError> {
        self.decide_attention_turn_start(realm_id, namespace, binding_id, offer)
            .await
    }

    async fn mark_unweighed(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
        written_by: AttentionWriteAttribution,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        self.mark_attention_unweighed(
            realm_id,
            namespace,
            binding_id,
            expected_binding_revision,
            written_by,
        )
        .await
    }

    async fn complete_turn(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
        weighed_through_item_revision: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        self.complete_attention_turn(
            realm_id,
            namespace,
            binding_id,
            item_revision,
            offered_starts,
            weighed_through_item_revision,
        )
        .await
    }

    async fn withdraw_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        self.withdraw_attention_turn_start(
            realm_id,
            namespace,
            binding_id,
            item_revision,
            offered_starts,
        )
        .await
    }

    async fn record_turn_ended(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        end: &AttentionTurnEnd,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        self.record_attention_turn_ended(realm_id, namespace, binding_id, end)
            .await
    }

    async fn classify_attempt(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        ask: AttentionAttemptAsk,
    ) -> Result<AttentionAttemptReading, AttentionLedgerError> {
        self.classify_attention_attempt(realm_id, namespace, binding_id, &ask)
            .await
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl AttentionWeighingLedger for SqliteWorkGraphStore {
    async fn turn_starts(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        turn_starts_enabled: bool,
    ) -> Result<AttentionTurnStarts, AttentionLedgerError> {
        let reading = WorkGraphStore::read_attention_weighing(
            self,
            realm_id,
            namespace,
            binding_id,
            turn_starts_enabled,
        )
        .await?;
        Ok(reading.turn_starts)
    }

    async fn ledger_row(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<AttentionLedgerRow>, AttentionLedgerError> {
        self.attention_ledger_row(realm_id, namespace, binding_id)
    }

    async fn decide_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        offer: AttentionTurnStartOffer,
    ) -> Result<AttentionTurnStartDecision, AttentionLedgerError> {
        self.decide_attention_turn_start_at(
            realm_id,
            namespace,
            binding_id,
            offer,
            WeighingClock::Store,
        )
    }

    async fn mark_unweighed(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        expected_binding_revision: u64,
        written_by: AttentionWriteAttribution,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        self.mark_attention_unweighed_at(
            realm_id,
            namespace,
            binding_id,
            expected_binding_revision,
            written_by,
            WeighingClock::Store,
        )
    }

    async fn complete_turn(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
        weighed_through_item_revision: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        self.complete_attention_turn(
            realm_id,
            namespace,
            binding_id,
            item_revision,
            offered_starts,
            weighed_through_item_revision,
        )
    }

    async fn withdraw_turn_start(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        item_revision: u64,
        offered_starts: u64,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        self.withdraw_attention_turn_start(
            realm_id,
            namespace,
            binding_id,
            item_revision,
            offered_starts,
        )
    }

    async fn record_turn_ended(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        end: &AttentionTurnEnd,
    ) -> Result<AttentionWeighing, AttentionLedgerError> {
        self.record_attention_turn_ended(realm_id, namespace, binding_id, end)
    }

    async fn classify_attempt(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        ask: AttentionAttemptAsk,
    ) -> Result<AttentionAttemptReading, AttentionLedgerError> {
        self.classify_attention_attempt_at(
            realm_id,
            namespace,
            binding_id,
            &ask,
            WeighingClock::Store,
        )
    }
}

/// The identity of one attempt to start an attention turn, the same value
/// from the record of its start to its last disposition: which binding, and
/// the count of starts its record held after this start. Two attempts of one
/// binding differ in the count; nothing else is part of the identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttentionTurnAttempt {
    pub realm_id: String,
    pub namespace: WorkNamespace,
    pub binding_id: WorkAttentionBindingId,
    /// The record's count of starts after this start. It is at least one.
    pub starts: u64,
}

/// One committed start of an attention turn, as it is handed to whoever runs
/// the turn: the attempt, and the item revision the turn was started at. The
/// revision is not part of the attempt's identity; it travels with it as the
/// fence of its completion. Its members are private to this module. A start
/// the store committed makes one, the read of a record that says a start is
/// outstanding makes one, and so does the read of a carrier
/// (`Self::from_carrier`). What a carrier says is believed by nobody: the
/// completion it is offered with is the machine's to accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartedAttentionTurn {
    attempt: AttentionTurnAttempt,
    item_revision: u64,
    /// The count of an earlier start of this binding that ended incomplete,
    /// with effects unknown, and that nobody acknowledged since: the
    /// record's member, read when this turn was made. `None` for none.
    earlier_incomplete_end_starts: Option<u64>,
}

/// The version of the durable form `StartedAttentionTurn::carrier` writes.
const ATTENTION_TURN_CARRIER_VERSION: u64 = 1;

/// Version 1 of the carrier, as it is read back: every member is required
/// and no other member is known.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AttentionTurnCarrierV1 {
    /// Read before the rest and compared there.
    #[serde(rename = "version")]
    _version: u64,
    attempt: AttentionTurnAttempt,
    item_revision: u64,
    /// Written only when the turn names one, so a carrier of a turn that
    /// names none is the form it always was.
    #[serde(default)]
    earlier_incomplete_end_starts: Option<u64>,
}

/// Why a carrier was not read as a started turn. Nothing is completed from a
/// carrier that was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum AttentionTurnCarrierRefusal {
    /// The carrier names a version this binary does not know. It is closed:
    /// never read as the form this binary writes.
    UnknownVersion { found: u64 },
    /// Not a carrier of the known version: it names no version, a member is
    /// missing or of another type, it holds a member that version does not
    /// have, or its attempt names no start.
    Unreadable { detail: String },
}

impl StartedAttentionTurn {
    /// The durable form of this turn: what a dispatcher keeps with the run it
    /// hands the turn to, so that the turn's end can be recorded by a process
    /// that did not start it.
    pub fn carrier(&self) -> serde_json::Value {
        let mut carrier = serde_json::json!({
            "version": ATTENTION_TURN_CARRIER_VERSION,
            "attempt": {
                "realm_id": self.attempt.realm_id,
                "namespace": self.attempt.namespace.as_str(),
                "binding_id": self.attempt.binding_id.as_str(),
                "starts": self.attempt.starts,
            },
            "item_revision": self.item_revision,
        });
        if let (Some(starts), Some(members)) =
            (self.earlier_incomplete_end_starts, carrier.as_object_mut())
        {
            members.insert(
                "earlier_incomplete_end_starts".to_string(),
                serde_json::Value::from(starts),
            );
        }
        carrier
    }

    /// Read a carrier back. The version is read first, so a carrier of a
    /// later version is refused as that, whatever else it holds.
    pub fn from_carrier(carrier: &serde_json::Value) -> Result<Self, AttentionTurnCarrierRefusal> {
        let found = carrier
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| AttentionTurnCarrierRefusal::Unreadable {
                detail: "the carrier names no version".to_string(),
            })?;
        if found != ATTENTION_TURN_CARRIER_VERSION {
            return Err(AttentionTurnCarrierRefusal::UnknownVersion { found });
        }
        let AttentionTurnCarrierV1 {
            _version: _,
            attempt,
            item_revision,
            earlier_incomplete_end_starts,
        } = AttentionTurnCarrierV1::deserialize(carrier).map_err(|error| {
            AttentionTurnCarrierRefusal::Unreadable {
                detail: error.to_string(),
            }
        })?;
        if attempt.starts == 0 {
            return Err(AttentionTurnCarrierRefusal::Unreadable {
                detail: "the carrier's attempt names no start".to_string(),
            });
        }
        Ok(Self {
            attempt,
            item_revision,
            earlier_incomplete_end_starts,
        })
    }

    /// The attempt's identity.
    pub fn attempt(&self) -> &AttentionTurnAttempt {
        &self.attempt
    }

    pub fn binding_id(&self) -> &WorkAttentionBindingId {
        &self.attempt.binding_id
    }

    /// The item revision the turn was started at.
    pub fn item_revision(&self) -> u64 {
        self.item_revision
    }

    /// The count of starts after this one, as the machine answered it.
    pub fn starts(&self) -> u64 {
        self.attempt.starts
    }

    /// The count of starts the start was offered under: one less than the
    /// count the machine answered.
    pub fn offered_starts(&self) -> u64 {
        self.attempt.starts.saturating_sub(1)
    }

    /// The count of an earlier start of this binding that ended incomplete,
    /// with effects unknown, and that nobody acknowledged since; `None`
    /// for none. A producer reads it when it hands this turn over, to tell
    /// the turn's model that an earlier turn for this work was cut off and
    /// that what it did is not known.
    pub fn earlier_incomplete_end_starts(&self) -> Option<u64> {
        self.earlier_incomplete_end_starts
    }

    /// What a record says of an earlier incomplete end, for a turn made
    /// from that record: its member, where it is set and names a start
    /// before this one.
    fn earlier_incomplete_end_in(weighing: &AttentionWeighing, starts: u64) -> Option<u64> {
        let ended = weighing.incomplete_end_starts;
        (ended != 0 && ended < starts).then_some(ended)
    }

    /// The start a ledger row says is outstanding for `binding`, `None`
    /// when the row's record is not at "started".
    fn outstanding(
        binding: &WorkAttentionBinding,
        row: Option<&AttentionLedgerRow>,
    ) -> Option<Self> {
        let weighing = row?.weighing;
        (weighing.record == AttentionWeighingRecord::Started && weighing.starts > 0).then(|| Self {
            attempt: AttentionTurnAttempt {
                realm_id: binding.work_ref.realm_id.clone(),
                namespace: binding.work_ref.namespace.clone(),
                binding_id: binding.binding_id.clone(),
                starts: weighing.starts,
            },
            item_revision: weighing.weighed_item_revision,
            earlier_incomplete_end_starts: Self::earlier_incomplete_end_in(
                &weighing,
                weighing.starts,
            ),
        })
    }
}

/// How a hand-over did not happen, as the one who made it knows it.
#[derive(Debug)]
pub enum AttentionTurnHandOverError<E> {
    /// The admission that was to take the turn answered, in the hand-over's
    /// own call, that it did not take it. The attempt started nothing, and
    /// its start is withdrawn.
    Refused(E),
    /// Anything else: an error, a timeout. It does not say whether the turn
    /// was taken, so the start stays recorded.
    Failed(E),
}

/// Where a started turn goes: the one thing this module does not do itself.
/// It is called once per committed start, after the record of that start is
/// written, and never on any other answer.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait AttentionTurnHandOver {
    type Error;

    /// A later external dependency cleared while a start was outstanding.
    /// Only a prompt to check this binding once at resolution. This neither
    /// hands over a turn nor changes the outcome of the offer.
    fn dependency_waiting(&self, _binding: &WorkAttentionBinding) {}

    /// The offered item revision is newer than the outstanding start.
    /// Check the binding once at resolution. If a dependency also cleared,
    /// `dependency_waiting` supplies that prompt instead.
    fn write_waiting(&self, _binding: &WorkAttentionBinding) {}

    async fn hand_over(
        &self,
        turn: &StartedAttentionTurn,
    ) -> Result<(), AttentionTurnHandOverError<Self::Error>>;
}

/// Why no turn was started: the machine's verdict, as this crate tells it
/// outside. It is never a committed start.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttentionTurnNotStarted {
    /// The host has not opted in to starting attention turns. Nothing was
    /// written, whatever the record says.
    OptedOut,
    /// The record is weighed at the item's revision: no turn is owed.
    UpToDate,
    /// A start is outstanding and no second turn is started until its end.
    /// `outstanding` is that start as the record names it, read after the
    /// verdict; it is `None` when the record no longer read "started" then.
    AlreadyStarted {
        outstanding: Option<StartedAttentionTurn>,
    },
    /// The record's claim is lost: the target no longer holds the claim the
    /// record is bound to, its own claim lapsed, or another owner holds the
    /// item.
    ClaimLost,
    /// The binding is not active.
    NotActive,
    /// The binding has no record: it is never called owed.
    NoRecord,
    /// The ledger's evidence does not carry the record.
    Untrusted,
    /// The binding was created beside a start nobody accounted for.
    Unresolved,
    /// The host's continuity witness does not carry the ledger: nothing
    /// starts until it does.
    ContinuityNotCarried,
    /// The host's witness carries the ledger and the store was written past
    /// it by a writer that knows no ledger (an earlier build, or a store
    /// object that holds no witness): nothing starts until a declared
    /// restore. It names the cause and no number.
    StoreWrittenPastTheLedger,
    /// The record's latest start ended incomplete, with effects unknown,
    /// and no write by another than a pursuer is marked past the revision
    /// it was started at: nothing starts and nothing was written. The
    /// record waits for such a write or for a reconciliation.
    EndedIncomplete,
    /// A turn is owed and the machine refused this offer: the caller's
    /// reading of the item or of the binding is behind, or the offer was made
    /// under a count the record has passed.
    OfferRefused,
    /// A turn is owed and is not started now: members that pursue the item
    /// answered each other's named writes, each inside the turn the write
    /// before it had owed, and this start would be link `starts` of that
    /// chain, past the `limit`. Nothing was written and the turn stays
    /// owed: the next marked write of the item that is not a pursuer's
    /// write made inside its own turn owes a turn that starts.
    ExchangeLimit { starts: u64, limit: u64 },
}

/// The store's decision as it is told outside this crate: the count of a
/// committed start, or why nothing started. One arm for each decision.
fn told_outside(
    decision: AttentionTurnStartDecision,
    outstanding: Option<StartedAttentionTurn>,
) -> Result<u64, AttentionTurnNotStarted> {
    match decision {
        AttentionTurnStartDecision::Started { starts } => Ok(starts),
        AttentionTurnStartDecision::UpToDate => Err(AttentionTurnNotStarted::UpToDate),
        AttentionTurnStartDecision::AlreadyStarted
        | AttentionTurnStartDecision::AlreadyStartedBehind
        | AttentionTurnStartDecision::AlreadyStartedWithDependency => {
            Err(AttentionTurnNotStarted::AlreadyStarted { outstanding })
        }
        AttentionTurnStartDecision::ClaimLost => Err(AttentionTurnNotStarted::ClaimLost),
        AttentionTurnStartDecision::NotActive => Err(AttentionTurnNotStarted::NotActive),
        AttentionTurnStartDecision::NoRecord => Err(AttentionTurnNotStarted::NoRecord),
        AttentionTurnStartDecision::Untrusted => Err(AttentionTurnNotStarted::Untrusted),
        AttentionTurnStartDecision::Unresolved => Err(AttentionTurnNotStarted::Unresolved),
        AttentionTurnStartDecision::OptedOut => Err(AttentionTurnNotStarted::OptedOut),
        AttentionTurnStartDecision::ContinuityNotCarried => {
            Err(AttentionTurnNotStarted::ContinuityNotCarried)
        }
        AttentionTurnStartDecision::StoreWrittenPastTheLedger => {
            Err(AttentionTurnNotStarted::StoreWrittenPastTheLedger)
        }
        AttentionTurnStartDecision::EndedIncomplete => {
            Err(AttentionTurnNotStarted::EndedIncomplete)
        }
        AttentionTurnStartDecision::Refused { refusal } => {
            tracing::debug!(
                ?refusal,
                "the machine refused the offer of an owed attention turn start"
            );
            Err(AttentionTurnNotStarted::OfferRefused)
        }
        AttentionTurnStartDecision::NotStarted { cause } => match cause {
            crate::store::AttentionTurnNotStartedCause::ExchangeLimit { starts, limit } => {
                Err(AttentionTurnNotStarted::ExchangeLimit { starts, limit })
            }
        },
    }
}

/// What became of one call to `start_owed_attention_turn`.
#[derive(Debug)]
pub enum AttentionTurnStart<E> {
    /// The start is recorded and the turn was handed over.
    HandedOver(StartedAttentionTurn),
    /// The start was recorded and the hand-over was refused as not taken.
    /// `withdrawal` says whether the start was taken back: when it was, the
    /// turn is owed again under the next count.
    HandOverRefused {
        attempt: AttentionTurnAttempt,
        item_revision: u64,
        error: E,
        withdrawal: Result<(), AttentionTurnRefusal>,
    },
    /// The start is recorded and the hand-over failed without saying whether
    /// the turn was taken. The record stays at "started": nothing was undone,
    /// and no later call starts the turn again. The attempt is named here,
    /// not handed back as a started turn: nobody completes a turn that is
    /// not known to have run.
    HandOverFailed {
        attempt: AttentionTurnAttempt,
        item_revision: u64,
        error: E,
    },
    /// Nothing was started and nothing was handed over.
    NotStarted(AttentionTurnNotStarted),
}

/// Why a call asked the machine nothing, or what the store refused. The
/// record is as it was.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AttentionTurnRefusal {
    /// The item handed in is not the one the binding is bound to. Nothing
    /// was read and nothing was asked.
    #[error("the item is not the attention binding's item")]
    NotTheBindingsItem,
    /// The store has no weighing ledger this path reaches.
    #[error("the WorkGraph store has no attention weighing ledger")]
    NoLedger,
    /// The store's ledger is of a version this build does not know.
    #[error(
        "the attention weighing ledger is of version {version}, which this build does not know"
    )]
    UnknownLedgerVersion { version: i64 },
    /// The store's weighing ledger is of an earlier version than this
    /// binary writes. A host migrates it when it creates or starts its
    /// ledger; until then this binary neither reads nor writes it, nothing
    /// is recorded and nothing starts.
    #[error(
        "the WorkGraph store's attention weighing ledger is of the earlier version {version}; \
         a host migrates it when it creates or starts its ledger"
    )]
    EarlierLedgerVersion { version: i64 },
    /// The acknowledgment of an incomplete end was asked while a later
    /// start of the binding is outstanding, the start counted
    /// `outstanding_starts`. Nothing was written. That start's own end
    /// or its ordinary reconciliation comes first; the acknowledgment is
    /// asked again after it.
    #[error(
        "the acknowledgment of an incomplete end waits for the binding's outstanding start \
         (start {outstanding_starts}) to end; nothing was written"
    )]
    AcknowledgmentAwaitsALaterStart { outstanding_starts: u64 },
    /// The ledger's commit of this act failed, and whether it committed
    /// is NOT known: the act may be recorded or not. It is not a refusal
    /// of the act and not a store failure with nothing written. The
    /// caller reads the record before anything else and does not repeat
    /// the act blindly. For a start: nothing was handed over on this
    /// answer, and the next offer is decided by the machine from the
    /// record (it starts the turn if the start was not recorded, and
    /// answers the outstanding start if it was).
    #[error(
        "the attention weighing ledger's commit of this act failed and whether it \
         committed is not known; read the record before repeating the act: {detail}"
    )]
    CommitNotKnown { detail: String },
    /// The binding's record cannot be read as one this build knows. It is
    /// closed: never read as "no record".
    #[error("the weighing record of attention binding {binding_id} cannot be read: {detail}")]
    RecordUnreadable { binding_id: String, detail: String },
    /// Another writer changed the binding's record since it was read.
    #[error("the weighing record of attention binding {binding_id} was written by another writer")]
    RecordChanged { binding_id: String },
    /// The machine refused the act (`act` names it for a log): the record
    /// does not allow it. A completion or a withdrawal that is not of the
    /// outstanding start answers this, and so does one on a ledger the
    /// host's continuity witness does not carry: that ledger is closed
    /// until a declared restore, nothing was written, and the same act is
    /// not offered again before it.
    #[error("the machine refused {act}")]
    Refused { act: &'static str },
    /// The host's continuity witness refused or could not make its
    /// announcement durable. After a start this means: hand nothing over,
    /// though the start may be recorded. After a completion or a withdrawal
    /// the record is unchanged, and the same act is offered again later.
    #[error("the continuity witness did not carry the act: {detail}")]
    ContinuityWitness { detail: String },
    /// The ledger is enrolled with a continuity witness and this store
    /// handle holds none: a completion, a withdrawal or a reconciliation
    /// through it is refused and nothing is written.
    #[error("this store handle holds no continuity witness for the enrolled ledger")]
    WitnessNotHeld,
    /// The host's continuity witness does not carry the ledger, and the
    /// read that was asked answers only for a carried ledger.
    #[error("the host's continuity witness does not carry the attention weighing ledger")]
    ContinuityNotCarried,
    /// The host's witness carries the ledger and the store was written past
    /// it by a writer that knows no ledger. A read of the ledger's records
    /// and every resolution (a completion, a withdrawal, a turn's end, a
    /// reconciliation) answer this: nothing was listed and nothing was
    /// written, and the same act is not offered again before a declared
    /// restore. It names the cause and no number.
    #[error(
        "the WorkGraph store was written past the attention weighing ledger by a writer that \
         knows no ledger; a declared restore comes first"
    )]
    StoreWrittenPastTheLedger,
    /// A resolution of the ledger's continuity was announced to the host's
    /// witness and is not counted yet. Nothing is refused and the ledger is
    /// not closed: the same ask is to be made again later, after an act
    /// that settles (a decision, the ask whether an attempt may be handed
    /// over again, a completion, a withdrawal, a reconciliation, or the
    /// settling reading a host makes at its start). The store answers it
    /// to a read of the ledger's records, which never settles. None of the
    /// acts of this module is such a read today: each reads the witness
    /// with the settling reading.
    #[error(
        "a resolution of the attention weighing ledger's continuity is announced and not \
         counted yet: ask again later"
    )]
    AnnouncementOutstanding,
    /// The store could not answer.
    #[error("{0}")]
    Store(#[source] Box<WorkGraphError>),
}

impl From<AttentionLedgerError> for AttentionTurnRefusal {
    /// The store's refusal as it is told outside this crate. One arm for
    /// each.
    fn from(error: AttentionLedgerError) -> Self {
        match error {
            AttentionLedgerError::NoLedger => Self::NoLedger,
            AttentionLedgerError::UnknownLedgerVersion { version } => {
                Self::UnknownLedgerVersion { version }
            }
            AttentionLedgerError::EarlierLedgerVersion { version } => {
                Self::EarlierLedgerVersion { version }
            }
            AttentionLedgerError::UnreadableRow { binding_id, detail } => {
                Self::RecordUnreadable { binding_id, detail }
            }
            AttentionLedgerError::StaleRow { binding_id } => Self::RecordChanged { binding_id },
            AttentionLedgerError::Refused { act, refusal } => {
                tracing::debug!(
                    act,
                    ?refusal,
                    "the machine refused an attention weighing act"
                );
                Self::Refused { act }
            }
            AttentionLedgerError::ContinuityWitness { detail } => {
                Self::ContinuityWitness { detail }
            }
            AttentionLedgerError::WitnessNotHeld => Self::WitnessNotHeld,
            AttentionLedgerError::ContinuityNotCarried => Self::ContinuityNotCarried,
            AttentionLedgerError::StoreWrittenPastTheLedger => Self::StoreWrittenPastTheLedger,
            // Not settled yet: neither a closed ledger nor a refusal of the
            // act. The caller asks again later.
            AttentionLedgerError::AnnouncementOutstanding => Self::AnnouncementOutstanding,
            // Not a refusal of the record: the acknowledgment is asked
            // again once the outstanding start has ended.
            AttentionLedgerError::AcknowledgmentAwaitsALaterStart { outstanding_starts } => {
                Self::AcknowledgmentAwaitsALaterStart { outstanding_starts }
            }
            // Not known whether the act is recorded: its own answer,
            // never a store failure that wrote nothing.
            AttentionLedgerError::CommitNotKnown { detail } => Self::CommitNotKnown { detail },
            AttentionLedgerError::Store(error) => Self::Store(error),
        }
    }
}

/// A binding and the revision of its item, as the caller read them, after
/// the one check that the item is the binding's own. An offer is made from
/// nothing else, so no start is offered under another item's revision.
struct BindingWithItsItem<'a> {
    binding: &'a WorkAttentionBinding,
    item_revision: u64,
}

impl<'a> BindingWithItsItem<'a> {
    fn checked(
        item: &WorkItem,
        binding: &'a WorkAttentionBinding,
    ) -> Result<Self, AttentionTurnRefusal> {
        let work_ref = &binding.work_ref;
        if item.realm_id != work_ref.realm_id
            || item.namespace != work_ref.namespace
            || item.id != work_ref.item_id
        {
            return Err(AttentionTurnRefusal::NotTheBindingsItem);
        }
        Ok(Self {
            binding,
            item_revision: item.revision,
        })
    }

    /// The offer: the caller's readings, the count the record holds, the
    /// target the turn would be handed to, and the host's switch as the
    /// caller read it.
    fn offer(
        &self,
        offered_starts: u64,
        handover_target: &str,
        turn_starts_enabled: bool,
    ) -> AttentionTurnStartOffer {
        AttentionTurnStartOffer {
            expected_binding_revision: self.binding.machine_state.revision,
            projected_item_revision: self.item_revision,
            offered_starts,
            handover_target: handover_target.to_string(),
            turn_starts_enabled,
        }
    }
}

/// The producer needs a prompt even when the executor resolves the start
/// between the decision and the best available reading of the attempt.
async fn outstanding_after_decision<L, H>(
    ledger: &L,
    binding: &WorkAttentionBinding,
    decision: &AttentionTurnStartDecision,
    hand_over: &H,
) -> Result<Option<StartedAttentionTurn>, AttentionTurnRefusal>
where
    L: AttentionWeighingLedger + ?Sized,
    H: AttentionTurnHandOver + ?Sized,
{
    match decision {
        AttentionTurnStartDecision::AlreadyStartedWithDependency => {
            hand_over.dependency_waiting(binding);
        }
        AttentionTurnStartDecision::AlreadyStartedBehind => hand_over.write_waiting(binding),
        AttentionTurnStartDecision::AlreadyStarted => {}
        _ => return Ok(None),
    }
    let work_ref = &binding.work_ref;
    let row = ledger
        .ledger_row(&work_ref.realm_id, &work_ref.namespace, &binding.binding_id)
        .await?;
    Ok(StartedAttentionTurn::outstanding(binding, row.as_ref()))
}

/// Start the attention turn that is owed for `binding`, if the machine says
/// one may start.
///
/// `item` is the binding's item as the caller projected the turn from it,
/// and `binding` the binding as the caller read it: their revisions are what
/// the start is offered under. `turn_starts_enabled` is the host's switch as
/// the caller read it, handed to the machine as it is. The count the start
/// is offered under is the record's own, read a moment before the decision,
/// so here the offer is always under the current count: the fences that act
/// in this start are the verdict and the two revisions. The store decides
/// and, with the same write, records the start; only then is the turn handed
/// over. Every other answer comes back with nothing handed over.
pub(crate) async fn start_owed_attention_turn<L, H>(
    ledger: &L,
    item: &WorkItem,
    binding: &WorkAttentionBinding,
    handover_target: &str,
    turn_starts_enabled: bool,
    hand_over: &H,
) -> Result<AttentionTurnStart<H::Error>, AttentionTurnRefusal>
where
    L: AttentionWeighingLedger + ?Sized,
    H: AttentionTurnHandOver + ?Sized,
{
    let read = BindingWithItsItem::checked(item, binding)?;
    let work_ref = &binding.work_ref;
    if !turn_starts_enabled {
        // The host says it has not opted in, and such a host has no ledger.
        // The store's decision asks for the ledger before it asks the
        // machine, so the machine is asked the one question it answers
        // without a ledger first. "Opted out" and "not active" are its
        // verdicts and end the call with no ledger touched. Any other answer
        // says nothing about the switch, and the ordinary path decides.
        match ledger
            .turn_starts(
                &work_ref.realm_id,
                &work_ref.namespace,
                &binding.binding_id,
                turn_starts_enabled,
            )
            .await?
        {
            AttentionTurnStarts::OptedOut => {
                return Ok(AttentionTurnStart::NotStarted(
                    AttentionTurnNotStarted::OptedOut,
                ));
            }
            AttentionTurnStarts::NotActive => {
                return Ok(AttentionTurnStart::NotStarted(
                    AttentionTurnNotStarted::NotActive,
                ));
            }
            AttentionTurnStarts::OptedIn | AttentionTurnStarts::Unanswered => {}
        }
    }
    // A binding with no row is offered under zero, and the machine answers
    // that it has no record.
    let offered_starts = ledger
        .ledger_row(&work_ref.realm_id, &work_ref.namespace, &binding.binding_id)
        .await?
        .map_or(0, |row| row.weighing.starts);
    let decision = ledger
        .decide_turn_start(
            &work_ref.realm_id,
            &work_ref.namespace,
            &binding.binding_id,
            read.offer(offered_starts, handover_target, turn_starts_enabled),
        )
        .await?;
    let outstanding = outstanding_after_decision(ledger, binding, &decision, hand_over).await?;
    let starts = match told_outside(decision, outstanding) {
        Ok(starts) => starts,
        Err(not_started) => return Ok(AttentionTurnStart::NotStarted(not_started)),
    };
    // The start is recorded. From here on the record says "started" unless
    // the hand-over is refused as not taken. The record keeps the count of
    // an earlier start that ended incomplete through this start; it is read
    // here for the turn's producer. A read that fails names none: the turn
    // is handed over all the same, and the goal's status still reads it.
    let earlier_incomplete_end_starts = match ledger
        .ledger_row(&work_ref.realm_id, &work_ref.namespace, &binding.binding_id)
        .await
    {
        Ok(row) => row
            .and_then(|row| StartedAttentionTurn::earlier_incomplete_end_in(&row.weighing, starts)),
        Err(error) => {
            tracing::warn!(
                binding_id = %binding.binding_id,
                starts,
                ?error,
                "the record of a started attention turn was not read back; the turn does not say whether an earlier start ended incomplete"
            );
            None
        }
    };
    let turn = StartedAttentionTurn {
        attempt: AttentionTurnAttempt {
            realm_id: work_ref.realm_id.clone(),
            namespace: work_ref.namespace.clone(),
            binding_id: binding.binding_id.clone(),
            starts,
        },
        item_revision: read.item_revision,
        earlier_incomplete_end_starts,
    };
    match hand_over.hand_over(&turn).await {
        Ok(()) => Ok(AttentionTurnStart::HandedOver(turn)),
        Err(AttentionTurnHandOverError::Refused(error)) => {
            // The one withdrawal: the hand-over's own call answered that the
            // turn was not taken.
            let withdrawal = withdraw_attention_turn_start(ledger, &turn)
                .await
                .map(|_| ());
            if let Err(refusal) = &withdrawal {
                tracing::warn!(
                    binding_id = %turn.attempt.binding_id,
                    starts = turn.attempt.starts,
                    error = %refusal,
                    "the withdrawal of a refused hand-over's start did not succeed (the error says whether it was refused or its commit is not known); the record says whether the start still stands"
                );
            }
            let StartedAttentionTurn {
                attempt,
                item_revision,
                earlier_incomplete_end_starts: _,
            } = turn;
            Ok(AttentionTurnStart::HandOverRefused {
                attempt,
                item_revision,
                error,
                withdrawal,
            })
        }
        Err(AttentionTurnHandOverError::Failed(error)) => {
            tracing::warn!(
                binding_id = %turn.attempt.binding_id,
                item_id = %work_ref.item_id,
                starts = turn.attempt.starts,
                "an attention turn start is recorded and its hand-over failed; the record stays started"
            );
            let StartedAttentionTurn {
                attempt,
                item_revision,
                earlier_incomplete_end_starts: _,
            } = turn;
            Ok(AttentionTurnStart::HandOverFailed {
                attempt,
                item_revision,
                error,
            })
        }
    }
}

/// Record the end of a started turn.
///
/// `turn` is what the start handed over: the completion is offered at the
/// item revision that turn was started at and under the count its start was
/// offered under, so it completes that start and no other, whatever was done
/// to its binding meanwhile. The record is left weighed at the revision the
/// store recorded for the turn's own writes, inside those writes; a turn of
/// which it recorded none is weighed where it started. Nothing is said here
/// of how far the turn wrote: the store's entry does not read that word, and
/// it is handed the started revision. A refusal is the store's and is not
/// tried again here.
pub(crate) async fn complete_attention_turn<L>(
    ledger: &L,
    turn: &StartedAttentionTurn,
) -> Result<AttentionWeighing, AttentionTurnRefusal>
where
    L: AttentionWeighingLedger + ?Sized,
{
    let weighed = ledger
        .complete_turn(
            &turn.attempt.realm_id,
            &turn.attempt.namespace,
            &turn.attempt.binding_id,
            turn.item_revision,
            turn.offered_starts(),
            turn.item_revision,
        )
        .await?;
    Ok(weighed)
}

/// Take back the start of a turn whose hand-over was refused as not taken:
/// exactly that start, at its revision and count. The turn is owed again and
/// its count is spent.
pub(crate) async fn withdraw_attention_turn_start<L>(
    ledger: &L,
    turn: &StartedAttentionTurn,
) -> Result<AttentionWeighing, AttentionTurnRefusal>
where
    L: AttentionWeighingLedger + ?Sized,
{
    let withdrawn = ledger
        .withdraw_turn_start(
            &turn.attempt.realm_id,
            &turn.attempt.namespace,
            &turn.attempt.binding_id,
            turn.item_revision,
            turn.offered_starts(),
        )
        .await?;
    Ok(withdrawn)
}

// --- the end of a run that did not complete ---

/// How the run of a started turn's input ended, as the runtime's durable
/// record of that input says it. A raw fact: no reason is read from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionTurnRunTerminal {
    /// No terminal is on record for the turn's input: it has none yet, or
    /// the record is missing, could not be read, or is another input's.
    NoneOnRecord,
    /// The run completed. A completed run is settled by its completion
    /// only: offered as an end here, it is refused.
    Completed,
    /// The input ended without a completed run: it was abandoned,
    /// superseded or refused.
    EndedWithoutCompleting,
}

impl AttentionTurnRunTerminal {
    /// One arm for each.
    fn as_the_machine_names_it(self) -> AttentionRunTerminal {
        match self {
            Self::NoneOnRecord => AttentionRunTerminal::NoneOnRecord,
            Self::Completed => AttentionRunTerminal::Completed,
            Self::EndedWithoutCompleting => AttentionRunTerminal::EndedWithoutCompleting,
        }
    }
}

/// The end of the run of a started attention turn, as its caller read it
/// from the runtime's durable record of the input the start was handed over
/// as. Raw facts only: the machine decides what they mean, and the caller
/// chooses no verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttentionTurnRunEnd {
    /// How the input ended.
    pub terminal: AttentionTurnRunTerminal,
    /// The runtime's count of stage attempts of the input. Any stage at all
    /// means that a request of the turn may have left the process.
    pub stage_attempts: u64,
    /// The record is of the input whose key is this start's attempt
    /// identity ([`workgraph_attention_attempt_continuation_key`]). False
    /// when the record is missing, could not be read or is another input's.
    pub receipt_names_the_start: bool,
}

impl AttentionTurnRunEnd {
    /// No record of the turn's input was read. The machine refuses it and
    /// nothing is written.
    pub const fn none_on_record() -> Self {
        Self {
            terminal: AttentionTurnRunTerminal::NoneOnRecord,
            stage_attempts: 0,
            receipt_names_the_start: false,
        }
    }
}

/// What the record reads after the machine took the end of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionTurnEndRecorded {
    /// The start ended incomplete, with effects unknown: a request of the
    /// turn was staged, so what the run did is not known. The start is
    /// never handed over again and nothing starts for the revision it was
    /// started at. A turn is owed only once a write by another than a
    /// pursuer is marked past that revision, or after a reconciliation.
    EndedIncomplete,
    /// The turn's input was never staged, and no incomplete end stood
    /// unacknowledged when the start was made: the start is taken back,
    /// the record reads never weighed, and the turn is owed again under
    /// the next count.
    NeverStaged,
    /// The turn's input was never staged, and the start was made while an
    /// earlier incomplete end stood unacknowledged: the start is taken
    /// back and the record reads again what the start was made over
    /// (ended incomplete under the earlier count, baselined or weighed).
    /// What is owed next is the record's to say: a mark of a named
    /// writer's write that still stands is owed its turn, and without
    /// one nothing starts until the earlier end is acknowledged.
    NeverStagedUnderAnEarlierIncompleteEnd,
    /// The machine took the end and left the record in a state this module
    /// knows no meaning of for an ended run. Nothing is concluded from it
    /// here: the goal's status reads the record.
    RecordedOtherwise,
}

impl AttentionTurnEndRecorded {
    /// Whether the answer says that the start the end was offered for is
    /// settled: it is no longer outstanding, as ended incomplete or as
    /// taken back. `RecordedOtherwise` says nothing of the start, so it
    /// is not read as settled.
    pub const fn settles_the_start(self) -> bool {
        match self {
            Self::EndedIncomplete
            | Self::NeverStaged
            | Self::NeverStagedUnderAnEarlierIncompleteEnd => true,
            Self::RecordedOtherwise => false,
        }
    }
}

/// The record after an accepted end of the start counted `this_start`, as
/// it is told outside this crate. One arm for each record. A record that
/// reads ended incomplete says which start ended so by its marker's count:
/// this start, or an earlier one the record was put back to.
fn end_as_recorded(
    record: AttentionWeighingRecord,
    incomplete_end_starts: u64,
    this_start: u64,
) -> AttentionTurnEndRecorded {
    match record {
        AttentionWeighingRecord::EndedIncomplete => {
            if incomplete_end_starts == this_start {
                AttentionTurnEndRecorded::EndedIncomplete
            } else {
                AttentionTurnEndRecorded::NeverStagedUnderAnEarlierIncompleteEnd
            }
        }
        AttentionWeighingRecord::NeverWeighed => AttentionTurnEndRecorded::NeverStaged,
        // A start is made over a record that stands at a revision only
        // while an incomplete end is unacknowledged, and only such a start
        // is put back there.
        AttentionWeighingRecord::Baselined | AttentionWeighingRecord::Weighed => {
            AttentionTurnEndRecorded::NeverStagedUnderAnEarlierIncompleteEnd
        }
        AttentionWeighingRecord::NoRecord
        | AttentionWeighingRecord::Started
        | AttentionWeighingRecord::Unresolved => AttentionTurnEndRecorded::RecordedOtherwise,
    }
}

/// Offer the end of the run of `turn` to the machine, as the raw facts
/// `end` holds.
///
/// The end is offered for exactly that start: at the item revision the turn
/// was started at and under the count its start was offered under. The
/// machine makes the split. An end without a completed run whose record
/// names the start is "ended incomplete" when any stage attempt is counted,
/// and what a withdrawal leaves when none is: never weighed, or, for a
/// start made while an earlier incomplete end stood unacknowledged, the
/// record the start was made over. A completed run, no record,
/// and a record that does not name the start are refused, and so is an end
/// of another start; a refusal writes nothing and is not tried again here.
pub(crate) async fn record_attention_turn_ended<L>(
    ledger: &L,
    turn: &StartedAttentionTurn,
    end: AttentionTurnRunEnd,
) -> Result<AttentionTurnEndRecorded, AttentionTurnRefusal>
where
    L: AttentionWeighingLedger + ?Sized,
{
    let recorded = ledger
        .record_turn_ended(
            &turn.attempt.realm_id,
            &turn.attempt.namespace,
            &turn.attempt.binding_id,
            &AttentionTurnEnd {
                item_revision: turn.item_revision,
                offered_starts: turn.offered_starts(),
                terminal: end.terminal.as_the_machine_names_it(),
                stage_attempts: end.stage_attempts,
                receipt_names_the_start: end.receipt_names_the_start,
            },
        )
        .await?;
    Ok(end_as_recorded(
        recorded.record,
        recorded.incomplete_end_starts,
        turn.starts(),
    ))
}

// --- the same attempt, handed over a second time ---

/// What the caller of a second hand-over states about its hand-over target.
/// It is handed to the machine as it is given: what backs the statement is
/// the caller's to show, and nothing here checks it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AttentionTurnHandOverDeduplication {
    /// Nothing is stated: no attempt is handed over again.
    #[default]
    NotStated,
    /// The target takes one input per attempt, durably, across a restart: a
    /// second hand-over of the same attempt to the same target runs nothing.
    DurableForTheTarget,
}

impl AttentionTurnHandOverDeduplication {
    /// The statement as the machine names it. One arm for each.
    fn as_the_machine_names_it(self) -> AttentionHandoverDeduplication {
        match self {
            Self::NotStated => AttentionHandoverDeduplication::NotStated,
            Self::DurableForTheTarget => AttentionHandoverDeduplication::DurableForTheTarget,
        }
    }
}

/// Why an attempt was not handed over again: the machine's verdict, as this
/// crate tells it outside. Nothing was handed over and nothing was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionTurnNotHandedOverAgain {
    /// The record is trusted and is not started at this attempt's count:
    /// the attempt ended, was withdrawn or reconciled, or the record moved
    /// on.
    NotThisAttempt,
    /// The binding is not active, the host has not opted in, the host's
    /// continuity witness does not carry the ledger or the ledger's
    /// evidence does not carry the record: the machine says nothing of the
    /// attempt until that changes.
    Closed,
    /// The attempt is the outstanding start, and the target offered now is
    /// not the one the start was recorded for. The record waits for its
    /// reconciliation.
    AnotherTarget,
    /// The attempt is the outstanding start for the same target, and the
    /// caller stated no de-duplication: whether the first hand-over arrived
    /// is not known, so there is no second.
    DoNotResubmit,
    /// The attempt is the outstanding start, and the claim it was started
    /// under no longer stands. The record waits for its end or its
    /// reconciliation.
    ClaimLost,
}

/// The machine's verdict on an attempt as it is told outside this crate:
/// whether the attempt may be handed over again, or why not. One arm for
/// each verdict, and one verdict only allows it.
fn may_be_handed_over_again(
    verdict: AttentionAttemptVerdict,
) -> Result<(), AttentionTurnNotHandedOverAgain> {
    match verdict {
        AttentionAttemptVerdict::HandOverAgain => Ok(()),
        AttentionAttemptVerdict::NotThisAttempt => {
            Err(AttentionTurnNotHandedOverAgain::NotThisAttempt)
        }
        AttentionAttemptVerdict::AnotherTarget => {
            Err(AttentionTurnNotHandedOverAgain::AnotherTarget)
        }
        AttentionAttemptVerdict::DoNotResubmit => {
            Err(AttentionTurnNotHandedOverAgain::DoNotResubmit)
        }
        AttentionAttemptVerdict::ClaimLost => Err(AttentionTurnNotHandedOverAgain::ClaimLost),
        AttentionAttemptVerdict::Closed => Err(AttentionTurnNotHandedOverAgain::Closed),
    }
}

/// What became of one call to `hand_over_attention_turn_again`. In every
/// case the record is as it was: no start is recorded and none is taken
/// back.
#[derive(Debug)]
pub enum AttentionTurnHandOverAgain<E> {
    /// The machine allowed it and the hand-over took the turn: the turn as
    /// the record names it, the same attempt as before.
    HandedOver(StartedAttentionTurn),
    /// The machine allowed it and the hand-over answered that it did not
    /// take the turn. That says nothing of the first hand-over, which may
    /// have arrived: the start is not withdrawn.
    HandOverRefused { error: E },
    /// The machine allowed it and the hand-over failed without saying
    /// whether the turn was taken.
    HandOverFailed { error: E },
    /// The machine did not allow it: nothing was handed over.
    NotHandedOver(AttentionTurnNotHandedOverAgain),
}

/// Hand a started turn over a second time, if the machine says the same
/// attempt may be handed over again.
///
/// It is for a caller that finds a start outstanding and does not know
/// whether its hand-over arrived: after a restart, or after a hand-over that
/// failed without saying. `attempt` names that start. `handover_target` is
/// where the caller would hand it now, `deduplication` what the caller
/// states about that target and `turn_starts_enabled` the host's switch as
/// the caller read it: all three go to the store as they are given, and
/// nothing here compares or reads them. The machine answers from the record,
/// the claim, whether the target is the one the start was recorded for, and
/// the statement. Only its one verdict "hand over again" reaches
/// `hand_over`, with the turn as the record names it: this attempt at the
/// revision its start was recorded at. No start is recorded and no count is
/// spent, so the turn goes out under the attempt's own key a second time.
///
/// Nothing is taken back here. A second hand-over that is refused as not
/// taken says nothing of the first, so the record stays at "started", as it
/// does when the second hand-over fails. Nothing is retried.
pub(crate) async fn hand_over_attention_turn_again<L, H>(
    ledger: &L,
    attempt: &AttentionTurnAttempt,
    handover_target: &str,
    deduplication: AttentionTurnHandOverDeduplication,
    turn_starts_enabled: bool,
    hand_over: &H,
) -> Result<AttentionTurnHandOverAgain<H::Error>, AttentionTurnRefusal>
where
    L: AttentionWeighingLedger + ?Sized,
    H: AttentionTurnHandOver + ?Sized,
{
    let reading = ledger
        .classify_attempt(
            &attempt.realm_id,
            &attempt.namespace,
            &attempt.binding_id,
            AttentionAttemptAsk {
                attempt_starts: attempt.starts,
                handover_target: handover_target.to_string(),
                deduplication: deduplication.as_the_machine_names_it(),
                turn_starts_enabled,
            },
        )
        .await?;
    if let Err(not_again) = may_be_handed_over_again(reading.verdict) {
        return Ok(AttentionTurnHandOverAgain::NotHandedOver(not_again));
    }
    // The machine answered for the record it was given: that record is
    // started at this attempt's count, and the revision it holds is the one
    // the attempt's start was recorded at.
    let turn = StartedAttentionTurn {
        attempt: attempt.clone(),
        item_revision: reading.weighing.weighed_item_revision,
        earlier_incomplete_end_starts: StartedAttentionTurn::earlier_incomplete_end_in(
            &reading.weighing,
            attempt.starts,
        ),
    };
    match hand_over.hand_over(&turn).await {
        Ok(()) => Ok(AttentionTurnHandOverAgain::HandedOver(turn)),
        Err(AttentionTurnHandOverError::Refused(error)) => {
            tracing::warn!(
                binding_id = %attempt.binding_id,
                starts = attempt.starts,
                "a second hand-over of an attention turn was refused; the record stays started"
            );
            Ok(AttentionTurnHandOverAgain::HandOverRefused { error })
        }
        Err(AttentionTurnHandOverError::Failed(error)) => {
            tracing::warn!(
                binding_id = %attempt.binding_id,
                starts = attempt.starts,
                "a second hand-over of an attention turn failed; the record stays started"
            );
            Ok(AttentionTurnHandOverAgain::HandOverFailed { error })
        }
    }
}

// --- a resumed run that carries a started turn ---

/// Why a resumed run that carries a started turn is held: it is neither
/// resumed nor ended, and the ledger is asked again later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionTurnResumeHeld {
    /// The binding is not active, the host has not opted in, the host's
    /// continuity witness does not carry the ledger, or the ledger's
    /// evidence does not carry the record: the machine says nothing of the
    /// turn until that changes.
    Closed,
    /// The turn is the outstanding start, and it was recorded for another
    /// target than the one that would resume it. The record waits for its
    /// reconciliation.
    AnotherTarget,
    /// The turn is the outstanding start, and the claim it was started
    /// under no longer stands. The record waits for its end or its
    /// reconciliation.
    ClaimLost,
}

/// What a resumed run that carries a started turn does: the machine's
/// verdict on the turn's attempt, as this crate tells it outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionTurnResume {
    /// The turn is the record's outstanding start, recorded for this
    /// target: the run that carries it exists and goes on. Resuming it is
    /// no second hand-over.
    Continue,
    /// The record is trusted and is not started at the turn's count: the
    /// turn ended, was withdrawn or reconciled, or the record moved on.
    /// The run is superseded.
    Superseded,
    /// The run is held.
    Held(AttentionTurnResumeHeld),
}

/// The machine's verdict on an attempt, read for a resumed run. One arm for
/// each verdict. "Hand over again" and "do not resubmit" both say that the
/// attempt is the outstanding start for this target: the second forbids a
/// second hand-over, not the run that already exists.
fn resume_as_told_outside(verdict: AttentionAttemptVerdict) -> AttentionTurnResume {
    match verdict {
        AttentionAttemptVerdict::HandOverAgain | AttentionAttemptVerdict::DoNotResubmit => {
            AttentionTurnResume::Continue
        }
        AttentionAttemptVerdict::NotThisAttempt => AttentionTurnResume::Superseded,
        AttentionAttemptVerdict::Closed => {
            AttentionTurnResume::Held(AttentionTurnResumeHeld::Closed)
        }
        AttentionAttemptVerdict::AnotherTarget => {
            AttentionTurnResume::Held(AttentionTurnResumeHeld::AnotherTarget)
        }
        AttentionAttemptVerdict::ClaimLost => {
            AttentionTurnResume::Held(AttentionTurnResumeHeld::ClaimLost)
        }
    }
}

/// Ask what a resumed run that carries `turn` does, before it resumes.
///
/// A run that was handed a started turn and is resumed after a stop may no
/// longer be the binding's turn: its start may have been ended, withdrawn
/// or reconciled meanwhile, and another may be outstanding. The machine is
/// asked about the turn's attempt as it is asked for a second hand-over,
/// with the count of the turn, the target that would resume it and the
/// host's switch, each as it was given. Nothing is stated about the
/// target's de-duplication: a resume is no hand-over. The answer is the
/// machine's alone, nothing is written, and a store that cannot answer is
/// an error the caller holds the run on.
pub(crate) async fn resumed_attention_turn<L>(
    ledger: &L,
    turn: &StartedAttentionTurn,
    handover_target: &str,
    turn_starts_enabled: bool,
) -> Result<AttentionTurnResume, AttentionTurnRefusal>
where
    L: AttentionWeighingLedger + ?Sized,
{
    let attempt = turn.attempt();
    let reading = ledger
        .classify_attempt(
            &attempt.realm_id,
            &attempt.namespace,
            &attempt.binding_id,
            AttentionAttemptAsk {
                attempt_starts: attempt.starts,
                handover_target: handover_target.to_string(),
                deduplication: AttentionHandoverDeduplication::NotStated,
                turn_starts_enabled,
            },
        )
        .await?;
    Ok(resume_as_told_outside(reading.verdict))
}

// --- what a host outside this crate reaches ---

/// The dispatch-context key under which a turn's overlay carries the carrier
/// of the start the turn was handed over under. A turn whose overlay has no
/// such key was not started through the ledger.
pub const WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY: &str =
    "workgraph.attention_turn_start";

/// `overlay` with the carrier of `turn` on it. Whoever hands the turn over
/// puts it on the overlay of the input the turn is made from, so it is kept
/// with that input and is there again when the run is resumed.
pub fn workgraph_attention_overlay_with_started_turn(
    mut overlay: meerkat_core::service::TurnToolOverlay,
    turn: &StartedAttentionTurn,
) -> meerkat_core::service::TurnToolOverlay {
    overlay.dispatch_context.insert(
        WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY.to_string(),
        turn.carrier(),
    );
    overlay
}

/// The started turn a turn's overlay carries, `None` when it carries none.
/// A carrier that cannot be read is a refusal, never "none".
pub fn workgraph_attention_started_turn_from_overlay(
    overlay: Option<&meerkat_core::service::TurnToolOverlay>,
) -> Result<Option<StartedAttentionTurn>, AttentionTurnCarrierRefusal> {
    let Some(carrier) = overlay.and_then(|overlay| {
        overlay
            .dispatch_context
            .get(WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY)
    }) else {
        return Ok(None);
    };
    StartedAttentionTurn::from_carrier(carrier).map(Some)
}

/// The key under which the continuation of a ledger-started turn is handed
/// to a session: one key for one attempt, made of the attempt's identity and
/// nothing else. The same attempt handed over a second time, whatever its
/// binding and its item have become meanwhile, is the same input to a
/// session that takes one input per key once; a later attempt of the same
/// binding is another input. A ledger-started turn is handed over under
/// this key only.
pub fn workgraph_attention_attempt_continuation_key(attempt: &AttentionTurnAttempt) -> String {
    // The four members as one JSON list: no two attempts share a key,
    // whatever characters a realm or a namespace holds.
    format!(
        "workgraph_attention_start:{}",
        serde_json::json!([
            attempt.realm_id,
            attempt.namespace.as_str(),
            attempt.binding_id.as_str(),
            attempt.starts,
        ])
    )
}

/// The session-only target for hosts without a durable admission history.
pub fn workgraph_attention_session_handover_target(session_id: &meerkat_core::SessionId) -> String {
    workgraph_attention_session_target(session_id, None)
}

/// Name the target identically at start and recovery. The runtime supplies
/// the identity of the durable history keeping the session's admission
/// keys. The ledger compares the complete name, including that identity.
pub fn workgraph_attention_session_target(
    session_id: &meerkat_core::SessionId,
    history: Option<uuid::Uuid>,
) -> String {
    match history {
        Some(id) => format!("{session_id}@{id}"),
        None => session_id.to_string(),
    }
}

/// A store's attention weighing ledger, as `WorkGraphStore` hands it to this
/// crate's turn-start path. Only this crate makes one, so a store of another
/// crate answers with none and starts and completes no attention turn.
pub struct AttentionLedgerHandle<'a> {
    ledger: &'a (dyn AttentionWeighingLedger + Send + Sync),
}

impl<'a> AttentionLedgerHandle<'a> {
    pub(crate) fn new(ledger: &'a (dyn AttentionWeighingLedger + Send + Sync)) -> Self {
        Self { ledger }
    }

    /// The ledger, for this crate's own entries.
    pub(crate) fn ledger(&self) -> &'a (dyn AttentionWeighingLedger + Send + Sync) {
        self.ledger
    }
}

impl WorkGraphService {
    /// Record the end of the attention turn `turn` names.
    ///
    /// The completion is offered through this crate's turn-start path, so it
    /// completes the turn's own start and no other. The turn must be of a
    /// realm and namespace this service is scoped to. A refusal leaves the
    /// record as it was and is not tried again here.
    pub async fn complete_attention_turn(
        &self,
        turn: &StartedAttentionTurn,
    ) -> Result<(), AttentionTurnRefusal> {
        let Some(handle) = self.store().attention_weighing_ledger() else {
            return Err(AttentionTurnRefusal::NoLedger);
        };
        self.scope(
            Some(turn.attempt.realm_id.clone()),
            Some(turn.attempt.namespace.clone()),
        )
        .map_err(|error| AttentionTurnRefusal::Store(Box::new(error)))?;
        complete_attention_turn(handle.ledger(), turn).await?;
        self.notify_attention_turn_resolved(turn.attempt());
        Ok(())
    }

    /// Take back the start of the attention turn `turn` names, because the
    /// turn did not run.
    ///
    /// It is for one case: the continuation that carried the turn ended with
    /// a typed outcome that says nothing of the turn ran (the admission did
    /// not take it, or it was refused as stale, superseded or abandoned
    /// before it ran). The turn is owed again and its count is spent. An
    /// error, a timeout or a crash is not such an outcome and sends nothing.
    /// The machine takes back only the outstanding start: a second
    /// withdrawal, or one of another start, is refused. The turn must be of
    /// a realm and namespace this service is scoped to.
    pub async fn withdraw_attention_turn_start(
        &self,
        turn: &StartedAttentionTurn,
    ) -> Result<(), AttentionTurnRefusal> {
        let Some(handle) = self.store().attention_weighing_ledger() else {
            return Err(AttentionTurnRefusal::NoLedger);
        };
        self.scope(
            Some(turn.attempt.realm_id.clone()),
            Some(turn.attempt.namespace.clone()),
        )
        .map_err(|error| AttentionTurnRefusal::Store(Box::new(error)))?;
        withdraw_attention_turn_start(handle.ledger(), turn).await?;
        self.notify_attention_turn_resolved(turn.attempt());
        Ok(())
    }

    /// Record that the run of the attention turn `turn` names ended without
    /// completing, as the raw facts `end` holds.
    ///
    /// `end` is what the runtime's durable record of the turn's input says:
    /// how the input ended, its count of stage attempts, and whether the
    /// record is of the input whose key is this start's attempt identity.
    /// The caller reads them and chooses nothing; the machine decides. With
    /// any stage attempt the start is recorded as ended incomplete, with
    /// effects unknown: it is never handed over again, and the binding
    /// starts no turn until a write by another is marked past the started
    /// revision or the record is reconciled. With none it is what a
    /// withdrawal leaves. A completed run is refused here (its completion
    /// settles it), and so are no record and a record of another input:
    /// nothing is written then. The turn must be of a realm and namespace
    /// this service is scoped to.
    pub async fn record_attention_turn_ended(
        &self,
        turn: &StartedAttentionTurn,
        end: AttentionTurnRunEnd,
    ) -> Result<AttentionTurnEndRecorded, AttentionTurnRefusal> {
        let Some(handle) = self.store().attention_weighing_ledger() else {
            return Err(AttentionTurnRefusal::NoLedger);
        };
        self.scope(
            Some(turn.attempt.realm_id.clone()),
            Some(turn.attempt.namespace.clone()),
        )
        .map_err(|error| AttentionTurnRefusal::Store(Box::new(error)))?;
        let recorded = record_attention_turn_ended(handle.ledger(), turn, end).await?;
        // An answer that settles the start says that the start is no longer
        // outstanding, whichever way the machine split the end and whatever
        // the record reads after it: a producer that waits behind the start
        // is told, and asks the decision again. The one answer that says
        // nothing of the start tells nobody.
        if recorded.settles_the_start() {
            self.notify_attention_turn_resolved(turn.attempt());
        }
        Ok(recorded)
    }

    /// Ask the ledger what a resumed run that carries `turn` does, before
    /// the run resumes.
    ///
    /// `handover_target` names where the run would resume (for a session,
    /// [`workgraph_attention_session_target`]); it goes to the
    /// ledger as it is given, with the host's switch as this service
    /// carries it. [`AttentionTurnResume::Continue`] is the only answer on
    /// which the run goes on. On [`AttentionTurnResume::Superseded`] the
    /// turn is no longer the binding's and the run is ended without
    /// running; on [`AttentionTurnResume::Held`], and on every error, the
    /// run is neither resumed nor ended and the ledger is asked again
    /// later. Nothing is written. The turn must be of a realm and namespace
    /// this service is scoped to.
    pub async fn resumed_attention_turn(
        &self,
        turn: &StartedAttentionTurn,
        handover_target: &str,
    ) -> Result<AttentionTurnResume, AttentionTurnRefusal> {
        let Some(handle) = self.store().attention_weighing_ledger() else {
            return Err(AttentionTurnRefusal::NoLedger);
        };
        self.scope(
            Some(turn.attempt.realm_id.clone()),
            Some(turn.attempt.namespace.clone()),
        )
        .map_err(|error| AttentionTurnRefusal::Store(Box::new(error)))?;
        resumed_attention_turn(
            handle.ledger(),
            turn,
            handover_target,
            self.attention_turn_starts_switch(),
        )
        .await
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use chrono::{DateTime, Duration, Utc};

    use super::{
        AttentionLedgerError, AttentionTurnAttempt, AttentionTurnCarrierRefusal,
        AttentionTurnHandOver, AttentionTurnHandOverAgain, AttentionTurnHandOverDeduplication,
        AttentionTurnHandOverError, AttentionTurnNotHandedOverAgain, AttentionTurnNotStarted,
        AttentionTurnRefusal, AttentionTurnStart, AttentionWeighing, AttentionWeighingLedger,
        StartedAttentionTurn, WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY,
        complete_attention_turn, hand_over_attention_turn_again, start_owed_attention_turn,
        workgraph_attention_attempt_continuation_key,
        workgraph_attention_overlay_with_started_turn, workgraph_attention_session_handover_target,
        workgraph_attention_started_turn_from_overlay,
    };
    use super::{
        AttentionTurnEndRecorded, AttentionTurnRunEnd, AttentionTurnRunTerminal,
        AttentionWriteAttribution,
    };
    use super::{AttentionTurnResume, AttentionTurnResumeHeld, resumed_attention_turn};
    use crate::machines::work_attention_lifecycle::AttentionWeighingRecord;
    use crate::store::AttentionWriter;
    use crate::store::KeptWitness;
    use crate::tool_surface::{
        AttentionProjectionCurrency, workgraph_attention_projection_currency,
    };
    use crate::{
        AttentionDelegatedAuthority, AttentionPauseRequest, AttentionProjectionPolicy,
        AttentionProjectionRequest, AttentionResumeRequest, BreakGlassAttentionReassignRequest,
        ClaimWorkItemRequest, GoalAttentionTarget, GoalCreateRequest, MemoryWorkGraphStore,
        ReleaseWorkItemRequest, SqliteWorkGraphStore, UpdateWorkItemRequest, WorkAttentionBinding,
        WorkAttentionMode, WorkCompletionPolicy, WorkGraphService, WorkItem, WorkNamespace,
        WorkOwner, WorkOwnerKey,
    };

    // --- the two stores every row runs on ---

    /// A store with its service, as a row needs it. Every row is written
    /// once and run on both implementations.
    trait Bench: Sized {
        type Store: AttentionWeighingLedger + Send + Sync + 'static;

        /// A new store. With `ledger` its weighing ledger is in place before
        /// anything is written to it.
        async fn open(ledger: bool) -> Self;

        /// A new store whose ledger is made while it holds no witness.
        async fn open_without_a_witness() -> Self;

        /// What a restart of the host reads.
        fn restart(self) -> Self;

        fn store(&self) -> Arc<Self::Store>;

        fn service(&self) -> &WorkGraphService;

        async fn ensure_ledger(&self);

        /// Tell the ledger that the store was put back from an older copy.
        async fn declare_restored(&self);

        /// Whether the store has a weighing ledger at all.
        async fn has_ledger(&self) -> bool;

        /// The store's own unweighed mark.
        async fn mark(
            &self,
            binding: &WorkAttentionBinding,
        ) -> Result<AttentionWeighing, AttentionLedgerError>;
    }

    /// The memory store. It has nothing a restart could read again, so its
    /// restart is the same store: the rows then show that a later call,
    /// which brings no state of its own, starts nothing.
    struct Memory {
        store: Arc<MemoryWorkGraphStore>,
        service: WorkGraphService,
    }

    impl Bench for Memory {
        type Store = MemoryWorkGraphStore;

        async fn open(ledger: bool) -> Self {
            let store = Arc::new(MemoryWorkGraphStore::new());
            store
                .hold_attention_continuity_witness(Arc::new(KeptWitness::default()))
                .await;
            if ledger {
                store.ensure_attention_weighing_ledger().await;
            }
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            Self { store, service }
        }

        async fn open_without_a_witness() -> Self {
            let store = Arc::new(MemoryWorkGraphStore::new());
            store.ensure_attention_weighing_ledger().await;
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            Self { store, service }
        }

        fn restart(self) -> Self {
            self
        }

        fn store(&self) -> Arc<MemoryWorkGraphStore> {
            self.store.clone()
        }

        fn service(&self) -> &WorkGraphService {
            &self.service
        }

        async fn ensure_ledger(&self) {
            self.store.ensure_attention_weighing_ledger().await;
        }

        async fn declare_restored(&self) {
            self.store
                .declare_attention_weighing_restored()
                .await
                .expect("the ledger's epoch");
        }

        async fn has_ledger(&self) -> bool {
            self.store.attention_ledger_head().await.is_some()
        }

        async fn mark(
            &self,
            binding: &WorkAttentionBinding,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.store
                .mark_attention_unweighed(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    binding.machine_state.revision,
                    AttentionWriteAttribution::NotStated,
                )
                .await
        }
    }

    /// The durable store over a WorkGraph file in a temporary directory. A
    /// restart is a new store object over the same file.
    struct Durable {
        dir: tempfile::TempDir,
        store: Arc<SqliteWorkGraphStore>,
        service: WorkGraphService,
        /// Kept by the row, not by the file: each store object holds it.
        witness: Arc<KeptWitness>,
    }

    impl Durable {
        fn over(dir: tempfile::TempDir, witness: Arc<KeptWitness>) -> Self {
            let store = Arc::new(
                SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite")).expect("open"),
            );
            store
                .hold_attention_continuity_witness(witness.clone())
                .expect("the store holds the row's witness");
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            Self {
                dir,
                store,
                service,
                witness,
            }
        }
    }

    impl Bench for Durable {
        type Store = SqliteWorkGraphStore;

        async fn open(ledger: bool) -> Self {
            let bench = Self::over(
                tempfile::tempdir().expect("temporary directory"),
                Arc::new(KeptWitness::default()),
            );
            if ledger {
                bench.ensure_ledger().await;
            }
            bench
        }

        async fn open_without_a_witness() -> Self {
            let dir = tempfile::tempdir().expect("temporary directory");
            let store = Arc::new(
                SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite")).expect("open"),
            );
            store
                .ensure_attention_weighing_ledger()
                .expect("the ledger");
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            Self {
                dir,
                store,
                service,
                witness: Arc::new(KeptWitness::default()),
            }
        }

        fn restart(self) -> Self {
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

        fn store(&self) -> Arc<SqliteWorkGraphStore> {
            self.store.clone()
        }

        fn service(&self) -> &WorkGraphService {
            &self.service
        }

        async fn ensure_ledger(&self) {
            self.store
                .ensure_attention_weighing_ledger()
                .expect("the ledger");
        }

        async fn declare_restored(&self) {
            self.store
                .declare_attention_weighing_restored()
                .expect("the ledger's epoch");
        }

        async fn has_ledger(&self) -> bool {
            match self.store.attention_ledger_head() {
                Ok(_) => true,
                Err(AttentionLedgerError::NoLedger) => false,
                Err(other) => panic!("the ledger's head could not be read: {other:?}"),
            }
        }

        async fn mark(
            &self,
            binding: &WorkAttentionBinding,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.store.mark_attention_unweighed_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                binding.machine_state.revision,
                AttentionWriteAttribution::NotStated,
                Utc::now(),
            )
        }
    }

    /// Each row, once on the memory store and once on the durable store.
    macro_rules! on_both_stores {
        ($($row:ident),+ $(,)?) => {$(
            mod $row {
                #[tokio::test]
                async fn memory() {
                    super::$row::<super::Memory>().await;
                }

                #[tokio::test]
                async fn sqlite() {
                    super::$row::<super::Durable>().await;
                }
            }
        )+};
    }

    // --- the hand-over a row gives the caller ---

    #[derive(Debug, PartialEq, Eq)]
    struct HandOverLost;

    #[derive(Clone, Copy)]
    enum Then {
        /// The turn reaches its runner.
        Runs,
        /// The hand-over fails without saying whether the turn was taken.
        Fails,
        /// The admission answers, in the hand-over's call, that it did not
        /// take the turn.
        Refuses,
        /// The host stops inside the hand-over.
        Panics,
    }

    /// The hand-over of a row. Before it does anything else it reads the
    /// binding's record from the ledger and keeps it beside the turn it was
    /// handed: what the ledger said at the moment of the hand-over.
    struct Runner<S> {
        store: Arc<S>,
        then: Then,
        seen: Mutex<Vec<(StartedAttentionTurn, Option<AttentionWeighing>)>>,
        waiting: Mutex<Vec<crate::WorkAttentionBindingId>>,
    }

    impl<S> Runner<S> {
        fn new(store: Arc<S>, then: Then) -> Self {
            Self {
                store,
                then,
                seen: Mutex::new(Vec::new()),
                waiting: Mutex::default(),
            }
        }

        fn seen(&self) -> Vec<(StartedAttentionTurn, Option<AttentionWeighing>)> {
            self.seen.lock().expect("the hand-overs seen").clone()
        }

        /// How many turns were handed over.
        fn count(&self) -> usize {
            self.seen.lock().expect("the hand-overs seen").len()
        }
    }

    #[async_trait]
    impl<S> AttentionTurnHandOver for Runner<S>
    where
        S: AttentionWeighingLedger + Send + Sync,
    {
        type Error = HandOverLost;

        fn write_waiting(&self, binding: &WorkAttentionBinding) {
            self.waiting
                .lock()
                .expect("waiting bindings")
                .push(binding.binding_id.clone());
        }

        async fn hand_over(
            &self,
            turn: &StartedAttentionTurn,
        ) -> Result<(), AttentionTurnHandOverError<HandOverLost>> {
            let attempt = turn.attempt();
            let record = self
                .store
                .ledger_row(&attempt.realm_id, &attempt.namespace, &attempt.binding_id)
                .await
                .expect("the ledger's read")
                .map(|row| row.weighing);
            self.seen
                .lock()
                .expect("the hand-overs seen")
                .push((turn.clone(), record));
            match self.then {
                Then::Runs => Ok(()),
                Then::Fails => Err(AttentionTurnHandOverError::Failed(HandOverLost)),
                Then::Refuses => Err(AttentionTurnHandOverError::Refused(HandOverLost)),
                Then::Panics => panic!("the host stops between the record and the run"),
            }
        }
    }

    // --- what the rows do to the store ---

    fn session_target() -> GoalAttentionTarget {
        GoalAttentionTarget::Session {
            session_id: meerkat_core::SessionId::new(),
        }
    }

    /// A pursued goal: an item and its binding.
    async fn goal(service: &WorkGraphService, title: &str) -> (WorkItem, WorkAttentionBinding) {
        goal_waiting_until(service, title, None).await
    }

    /// A pursued goal whose item waits until `not_before`, when one is
    /// given.
    async fn goal_waiting_until(
        service: &WorkGraphService,
        title: &str,
        not_before: Option<DateTime<Utc>>,
    ) -> (WorkItem, WorkAttentionBinding) {
        // Made by its own target: the service carries the target's key as
        // its commit origin, so the binding begins baselined.
        let target = session_target();
        let goal = service
            .as_the_target_of(&target)
            .create_goal(GoalCreateRequest {
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                realm_id: None,
                namespace: None,
                title: title.to_string(),
                description: None,
                target,
                mode: WorkAttentionMode::Pursue,
                completion_policy: WorkCompletionPolicy::SelfAttest,
                delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                projection_policy: AttentionProjectionPolicy::default(),
            })
            .await
            .expect("create goal");
        (goal.item, goal.attention)
    }

    async fn item_now(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
        service
            .get(None, None, item.id.clone())
            .await
            .expect("item")
    }

    /// A write that raises the item's revision and keeps its claim.
    async fn move_item(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
        let current = item_now(service, item).await;
        let moved = service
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
                external_refs: Vec::new(),
            })
            .await
            .expect("update");
        assert!(
            moved.revision > current.revision,
            "the write raises the revision"
        );
        moved
    }

    /// Claim the item under `owner`, with no lease or with one that ends at
    /// `lease_expires_at`.
    async fn claim(
        service: &WorkGraphService,
        item: &WorkItem,
        owner: WorkOwner,
        lease_expires_at: Option<DateTime<Utc>>,
    ) -> WorkItem {
        let current = item_now(service, item).await;
        service
            .claim(ClaimWorkItemRequest {
                id: current.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
                owner,
                lease_seconds: None,
                lease_expires_at,
            })
            .await
            .expect("claim")
    }

    async fn release(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
        let current = item_now(service, item).await;
        service
            .release(ReleaseWorkItemRequest {
                id: current.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
            })
            .await
            .expect("release")
    }

    /// The break-glass reassign: the replaced binding and its replacement.
    async fn reassign(
        service: &WorkGraphService,
        binding: &WorkAttentionBinding,
    ) -> (WorkAttentionBinding, WorkAttentionBinding) {
        let reassigned = service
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
            .expect("reassign");
        (reassigned.previous, reassigned.attention)
    }

    async fn pause(
        service: &WorkGraphService,
        binding: &WorkAttentionBinding,
    ) -> WorkAttentionBinding {
        service
            .pause_attention(AttentionPauseRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: binding.machine_state.revision,
                until: None,
            })
            .await
            .expect("pause")
            .attention
    }

    async fn resume(
        service: &WorkGraphService,
        binding: &WorkAttentionBinding,
    ) -> WorkAttentionBinding {
        service
            .resume_attention(AttentionResumeRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: binding.machine_state.revision,
            })
            .await
            .expect("resume")
            .attention
    }

    /// The binding's target, as the owner of a claim.
    fn target_owner(binding: &WorkAttentionBinding) -> WorkOwner {
        WorkOwner::new(binding.target.owner_key().expect("target key"))
    }

    fn millis(at: DateTime<Utc>) -> u64 {
        u64::try_from(at.timestamp_millis()).expect("after the epoch")
    }

    fn baselined_at(revision: u64) -> AttentionWeighing {
        AttentionWeighing {
            record: AttentionWeighingRecord::Baselined,
            weighed_item_revision: revision,
            ..Default::default()
        }
    }

    /// A record started at `revision` on an item nobody has claimed.
    fn started_unclaimed(revision: u64, starts: u64) -> AttentionWeighing {
        AttentionWeighing {
            record: AttentionWeighingRecord::Started,
            weighed_item_revision: revision,
            bound_claimed_at_utc_ms: 0,
            starts,
            started_claimed_at_utc_ms: 0,
            ..Default::default()
        }
    }

    fn unresolved() -> AttentionWeighing {
        AttentionWeighing {
            record: AttentionWeighingRecord::Unresolved,
            ..Default::default()
        }
    }

    // --- the caller, as the rows reach it ---

    /// The target every row's turn would be handed to. The caller passes it
    /// to the ledger as it is and compares it nowhere.
    const HANDOVER_TARGET: &str = "session-of-the-row";

    type Started = Result<AttentionTurnStart<HandOverLost>, AttentionTurnRefusal>;

    async fn start<B: Bench>(
        bench: &B,
        runner: &Runner<B::Store>,
        item: &WorkItem,
        binding: &WorkAttentionBinding,
    ) -> Started {
        start_with_the_switch(bench, runner, item, binding, true).await
    }

    /// A start asked with the host's switch as `turn_starts_enabled` says.
    async fn start_with_the_switch<B: Bench>(
        bench: &B,
        runner: &Runner<B::Store>,
        item: &WorkItem,
        binding: &WorkAttentionBinding,
        turn_starts_enabled: bool,
    ) -> Started {
        start_owed_attention_turn(
            bench.store().as_ref(),
            item,
            binding,
            HANDOVER_TARGET,
            turn_starts_enabled,
            runner,
        )
        .await
    }

    async fn complete<B: Bench>(
        bench: &B,
        turn: &StartedAttentionTurn,
    ) -> Result<AttentionWeighing, AttentionTurnRefusal> {
        complete_attention_turn(bench.store().as_ref(), turn).await
    }

    /// The started turn of `binding` at `item_revision` under the count
    /// `starts`, as a start makes one.
    fn started_turn(
        binding: &WorkAttentionBinding,
        item_revision: u64,
        starts: u64,
    ) -> StartedAttentionTurn {
        StartedAttentionTurn {
            attempt: AttentionTurnAttempt {
                realm_id: binding.work_ref.realm_id.clone(),
                namespace: binding.work_ref.namespace.clone(),
                binding_id: binding.binding_id.clone(),
                starts,
            },
            item_revision,
            earlier_incomplete_end_starts: None,
        }
    }

    /// The binding's record as the ledger stores it.
    async fn record<B: Bench>(
        bench: &B,
        binding: &WorkAttentionBinding,
    ) -> Option<AttentionWeighing> {
        bench
            .store()
            .ledger_row(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
            )
            .await
            .expect("the ledger's read")
            .map(|row| row.weighing)
    }

    /// The start was recorded and handed over: the turn.
    fn handed_over(outcome: Started) -> StartedAttentionTurn {
        match outcome {
            Ok(AttentionTurnStart::HandedOver(turn)) => turn,
            other => panic!("expected a turn handed over, got {other:?}"),
        }
    }

    /// Nothing was started, and the answer is the verdict `verdict`.
    fn assert_not_started(outcome: Started, verdict: &AttentionTurnNotStarted) {
        match outcome {
            Ok(AttentionTurnStart::NotStarted(answer)) => assert_eq!(&answer, verdict),
            other => panic!("expected nothing started with {verdict:?}, got {other:?}"),
        }
    }

    /// Nothing was started because a start is outstanding: that start, as
    /// the record names it.
    fn assert_already_started(outcome: Started) -> Option<StartedAttentionTurn> {
        match outcome {
            Ok(AttentionTurnStart::NotStarted(AttentionTurnNotStarted::AlreadyStarted {
                outstanding,
            })) => outstanding,
            other => panic!("expected an outstanding start, got {other:?}"),
        }
    }

    /// The machine refused the completion, and the store says so typed.
    fn assert_completion_refused(
        case: &str,
        answer: &Result<AttentionWeighing, AttentionTurnRefusal>,
    ) {
        assert!(
            matches!(answer, Err(AttentionTurnRefusal::Refused { .. })),
            "{case}: expected the machine's refusal, got {answer:?}"
        );
    }

    // --- the rows ---

    /// THE WHOLE PATH. A turn is owed on an item its target has claimed: the
    /// decision records the start, and the hand-over, which reads the ledger
    /// itself, finds that record already written. While the turn runs
    /// nothing starts. After its completion the next owed turn starts once,
    /// under the next count, and a record a mark made owed starts the same
    /// way.
    async fn attention_turn_is_recorded_then_handed_over_then_completed_and_the_next_starts_once<
        B: Bench,
    >() {
        let bench = B::open(true).await;
        let service = bench.service();
        let (item, binding) = goal(service, "the whole path").await;
        let runner = Runner::new(bench.store(), Then::Runs);

        // A new binding is baselined at its item's revision: nothing is owed.
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::UpToDate,
        );
        assert_eq!(runner.count(), 0);

        // The target claims the item. That write moves the item past the
        // baseline, so a turn is owed.
        let item = claim(
            service,
            &item,
            target_owner(&binding),
            Some(Utc::now() + Duration::hours(1)),
        )
        .await;
        let claimed_at = millis(item.claim.as_ref().expect("claim").claimed_at);
        let first = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(first.binding_id(), &binding.binding_id);
        assert_eq!(
            (
                first.item_revision(),
                first.offered_starts(),
                first.starts()
            ),
            (item.revision, 0, 1)
        );
        let started = AttentionWeighing {
            record: AttentionWeighingRecord::Started,
            weighed_item_revision: item.revision,
            bound_claimed_at_utc_ms: claimed_at,
            starts: 1,
            started_claimed_at_utc_ms: claimed_at,
            ..Default::default()
        };
        // The hand-over read the record of its own start.
        assert_eq!(runner.seen(), vec![(first.clone(), Some(started))]);
        assert_eq!(record(&bench, &binding).await, Some(started));

        // While the turn runs nothing starts, whatever the item does.
        assert_eq!(
            assert_already_started(start(&bench, &runner, &item, &binding).await),
            Some(first.clone())
        );
        let moved = move_item(service, &item).await;
        assert_eq!(
            assert_already_started(start(&bench, &runner, &moved, &binding).await),
            Some(first.clone())
        );
        assert_eq!(runner.count(), 1);
        assert_eq!(record(&bench, &binding).await, Some(started));

        // The turn's end.
        let weighed = complete(&bench, &first)
            .await
            .expect("the turn's own completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: AttentionWeighingRecord::Weighed,
                ..started
            }
        );

        // The item moved during the turn, so the next turn is owed. It
        // starts once, under the next count.
        let second = handed_over(start(&bench, &runner, &moved, &binding).await);
        assert_eq!(
            (
                second.item_revision(),
                second.offered_starts(),
                second.starts()
            ),
            (moved.revision, 1, 2)
        );
        assert_already_started(start(&bench, &runner, &moved, &binding).await);
        assert_eq!(runner.count(), 2);
        complete(&bench, &second)
            .await
            .expect("the second turn's own completion");

        // Weighed at the item's revision: nothing is owed.
        assert_not_started(
            start(&bench, &runner, &moved, &binding).await,
            &AttentionTurnNotStarted::UpToDate,
        );

        // A record the store's mark made owed starts the same way.
        let moved = move_item(service, &moved).await;
        bench.mark(&binding).await.expect("mark");
        let third = handed_over(start(&bench, &runner, &moved, &binding).await);
        assert_eq!(
            (
                third.item_revision(),
                third.offered_starts(),
                third.starts()
            ),
            (moved.revision, 2, 3)
        );
        assert_eq!(runner.count(), 3);
    }

    /// A RESTART WITH A STARTED RECORD. The turn was started and handed
    /// over, and the host restarts before its end. The next call reads the
    /// record and starts nothing: the answer says a start is outstanding, at
    /// the old revision and at a newer one. The turn's own completion,
    /// carried over the restart, is accepted, and then the next owed turn
    /// starts once.
    async fn attention_turn_started_before_a_restart_is_not_started_again<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "started, then a restart").await;
        let item = claim(
            bench.service(),
            &item,
            target_owner(&binding),
            Some(Utc::now() + Duration::hours(1)),
        )
        .await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let first = handed_over(start(&bench, &runner, &item, &binding).await);
        let started = record(&bench, &binding).await;
        assert_eq!(
            started.map(|weighing| weighing.record),
            Some(AttentionWeighingRecord::Started)
        );
        drop(runner);

        let bench = bench.restart();
        let service = bench.service();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_eq!(record(&bench, &binding).await, started);
        assert_eq!(
            assert_already_started(start(&bench, &runner, &item, &binding).await),
            Some(first.clone())
        );
        let moved = move_item(service, &item).await;
        assert_eq!(
            assert_already_started(start(&bench, &runner, &moved, &binding).await),
            Some(first.clone())
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, started);

        complete(&bench, &first)
            .await
            .expect("the turn's own completion, after the restart");
        let second = handed_over(start(&bench, &runner, &moved, &binding).await);
        assert_eq!(
            (
                second.item_revision(),
                second.offered_starts(),
                second.starts()
            ),
            (moved.revision, 1, 2)
        );
        assert_already_started(start(&bench, &runner, &moved, &binding).await);
        assert_eq!(runner.count(), 1);
    }

    /// A HAND-OVER THAT FAILS AFTER THE RECORD. The start is recorded and
    /// the hand-over answers that the turn did not reach its runner. The
    /// caller is told so with the turn, the record stays at "started", and
    /// after a restart nothing starts: no replay, at the old revision or a
    /// newer one.
    async fn attention_turn_whose_hand_over_fails_stays_started_and_is_not_replayed<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a hand-over that fails").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Fails);

        let turn = started_turn(&binding, item.revision, 1);
        match start(&bench, &runner, &item, &binding).await {
            Ok(AttentionTurnStart::HandOverFailed {
                attempt,
                item_revision,
                error,
            }) => {
                assert_eq!(error, HandOverLost);
                assert_eq!(&attempt, turn.attempt());
                assert_eq!(item_revision, item.revision);
            }
            other => panic!("expected a failed hand-over, got {other:?}"),
        }
        let started = started_unclaimed(item.revision, 1);
        assert_eq!(runner.seen(), vec![(turn, Some(started))]);
        assert_eq!(record(&bench, &binding).await, Some(started));
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_eq!(
            assert_already_started(start(&bench, &runner, &item, &binding).await),
            Some(started_turn(&binding, item.revision, 1))
        );
        let moved = move_item(bench.service(), &item).await;
        assert_eq!(
            assert_already_started(start(&bench, &runner, &moved, &binding).await),
            Some(started_turn(&binding, item.revision, 1))
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, Some(started));
    }

    /// A HOST THAT STOPS BETWEEN THE RECORD AND THE RUN. The hand-over
    /// panics: the call never returns. The record it left is "started", and
    /// after a restart nothing starts.
    async fn attention_turn_cut_off_between_the_record_and_the_run_is_not_replayed<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "cut off inside the hand-over").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Arc::new(Runner::new(bench.store(), Then::Panics));

        let call = tokio::spawn({
            let store = bench.store();
            let runner = runner.clone();
            let (item, binding) = (item.clone(), binding.clone());
            async move {
                start_owed_attention_turn(
                    store.as_ref(),
                    &item,
                    &binding,
                    HANDOVER_TARGET,
                    true,
                    runner.as_ref(),
                )
                .await
                .is_ok()
            }
        });
        let stopped = call.await;
        assert!(
            stopped
                .as_ref()
                .is_err_and(tokio::task::JoinError::is_panic),
            "the call must not return, got {stopped:?}"
        );
        let started = started_unclaimed(item.revision, 1);
        assert_eq!(
            runner
                .seen()
                .into_iter()
                .map(|(_, record)| record)
                .collect::<Vec<_>>(),
            vec![Some(started)]
        );
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_eq!(record(&bench, &binding).await, Some(started));
        assert_eq!(
            assert_already_started(start(&bench, &runner, &item, &binding).await),
            Some(started_turn(&binding, item.revision, 1))
        );
        let moved = move_item(bench.service(), &item).await;
        assert_eq!(
            assert_already_started(start(&bench, &runner, &moved, &binding).await),
            Some(started_turn(&binding, item.revision, 1))
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, Some(started));
    }

    /// A COMPLETION THAT ARRIVES LATE. The first turn's completion, offered
    /// once more while the second turn runs, completes nothing: the second
    /// start stays, before and after a restart, until its own completion.
    /// That one is accepted once.
    async fn attention_completion_of_an_earlier_start_completes_nothing<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a late completion").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let first = handed_over(start(&bench, &runner, &item, &binding).await);
        complete(&bench, &first)
            .await
            .expect("the first turn's completion");
        let item = move_item(bench.service(), &item).await;
        let second = handed_over(start(&bench, &runner, &item, &binding).await);
        let started = started_unclaimed(item.revision, 2);
        assert_eq!(record(&bench, &binding).await, Some(started));

        let late = complete(&bench, &first).await;
        assert_completion_refused("the first turn's completion, late", &late);
        assert_eq!(record(&bench, &binding).await, Some(started));
        drop(runner);

        let bench = bench.restart();
        let late = complete(&bench, &first).await;
        assert_completion_refused("the first turn's completion, after a restart", &late);
        assert_eq!(record(&bench, &binding).await, Some(started));

        let weighed = complete(&bench, &second)
            .await
            .expect("the second turn's own completion");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: AttentionWeighingRecord::Weighed,
                ..started
            }
        );
        let again = complete(&bench, &second).await;
        assert_completion_refused("the second turn's completion, twice", &again);
        assert_eq!(record(&bench, &binding).await, Some(weighed));
    }

    /// A REASSIGNMENT BESIDE A START NOBODY ACCOUNTED FOR. The binding is
    /// replaced while its turn runs. The replacement's record is unresolved
    /// and it starts nothing, before and after a restart and whatever the
    /// item does. The replaced binding starts nothing either. The turn it had
    /// started did end: its end is recorded for its own start, and that
    /// changes nothing for the replacement, which stays unresolved.
    async fn attention_binding_reassigned_beside_an_outstanding_start_starts_nothing<B: Bench>() {
        let bench = B::open(true).await;
        let (item, first) = goal(bench.service(), "reassigned while started").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &first).await);
        let started = started_unclaimed(item.revision, 1);

        let (replaced, replacement) = reassign(bench.service(), &first).await;
        assert_eq!(record(&bench, &replaced).await, Some(started));
        assert_eq!(record(&bench, &replacement).await, Some(unresolved()));
        let item = item_now(bench.service(), &item).await;
        assert_not_started(
            start(&bench, &runner, &item, &replacement).await,
            &AttentionTurnNotStarted::Unresolved,
        );
        assert_not_started(
            start(&bench, &runner, &item, &replaced).await,
            &AttentionTurnNotStarted::NotActive,
        );
        // The replaced binding's turn did end, and its end is recorded for
        // its own start. The replacement stays as it was.
        let ended = complete(&bench, &turn)
            .await
            .expect("the replaced binding's turn ends");
        let weighed = AttentionWeighing {
            record: AttentionWeighingRecord::Weighed,
            ..started
        };
        assert_eq!(ended, weighed);
        assert_eq!(record(&bench, &replacement).await, Some(unresolved()));
        assert_eq!(runner.count(), 1);
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        let moved = move_item(bench.service(), &item).await;
        for item in [&item, &moved] {
            assert_not_started(
                start(&bench, &runner, item, &replacement).await,
                &AttentionTurnNotStarted::Unresolved,
            );
        }
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &replaced).await, Some(weighed));
        assert_eq!(record(&bench, &replacement).await, Some(unresolved()));
    }

    /// BESIDE ANOTHER OWNER'S CLAIM. Another owner key holds the item: the
    /// start is refused, nothing is handed over and the record is not
    /// touched, before and after a restart. Its twin: the other owner
    /// releases the item and the same record starts.
    async fn attention_turn_is_not_started_beside_another_owners_claim<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "another owner's claim").await;
        let another = WorkOwner::new(WorkOwnerKey::agent("another").expect("owner key"));
        let item = claim(bench.service(), &item, another, None).await;
        let before = record(&bench, &binding).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::ClaimLost,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, before);
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::ClaimLost,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, before);

        let item = release(bench.service(), &item).await;
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(turn.starts(), 1);
        assert_eq!(runner.count(), 1);
    }

    /// A LAPSED CLAIM. The target's own claim has a lease that ended, and
    /// nobody observed the lapse: the item still carries the claim. The
    /// start is refused and nothing is handed over.
    async fn attention_turn_is_not_started_on_the_targets_lapsed_claim<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a lapsed claim").await;
        let item = claim(
            bench.service(),
            &item,
            target_owner(&binding),
            Some(Utc::now() + Duration::seconds(1)),
        )
        .await;
        let lease_end = item
            .claim
            .as_ref()
            .expect("claim")
            .lease_expires_at
            .expect("lease end");
        let before = record(&bench, &binding).await;
        let until_lapsed = (lease_end - Utc::now()).to_std().unwrap_or_default()
            + std::time::Duration::from_millis(50);
        tokio::time::sleep(until_lapsed).await;

        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::ClaimLost,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, before);
        assert!(
            item_now(bench.service(), &item).await.claim.is_some(),
            "nobody observed the lapse"
        );
    }

    /// A STORE WITHOUT THE LEDGER. The refusal names the missing ledger,
    /// nothing is handed over and nothing is written, before and after a
    /// restart.
    async fn attention_turn_is_not_started_by_a_store_without_the_ledger<B: Bench>() {
        let bench = B::open(false).await;
        let (item, binding) = goal(bench.service(), "no ledger").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let refused = start(&bench, &runner, &item, &binding).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::NoLedger)),
            "expected the missing ledger, got {refused:?}"
        );
        assert_eq!(runner.count(), 0);
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        let refused = start(&bench, &runner, &item, &binding).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::NoLedger)),
            "expected the missing ledger after a restart, got {refused:?}"
        );
        assert_eq!(runner.count(), 0);
        let row = bench
            .store()
            .ledger_row(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
            )
            .await;
        assert!(
            matches!(row, Ok(None) | Err(AttentionLedgerError::NoLedger)),
            "nothing wrote a row, got {row:?}"
        );
    }

    /// A RECORD THE LEDGER'S EVIDENCE DOES NOT CARRY. The store is declared
    /// put back from an older copy: the record reads untrusted, nothing is
    /// handed over and nothing is written on it, before and after a restart.
    async fn attention_turn_is_not_started_from_an_untrusted_record<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "an untrusted record").await;
        let item = move_item(bench.service(), &item).await;
        let before = record(&bench, &binding).await;
        bench.declare_restored().await;

        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::Untrusted,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, before);
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::Untrusted,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, before);
    }

    /// A BINDING OLDER THAN THE LEDGER. The store gets its ledger after the
    /// binding was created, so the binding has no record: nothing starts and
    /// no record comes into being.
    async fn attention_turn_is_not_started_for_a_binding_with_no_record<B: Bench>() {
        let bench = B::open(false).await;
        let (item, binding) = goal(bench.service(), "older than the ledger").await;
        bench.ensure_ledger().await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::NoRecord,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, None);
    }

    /// WHAT THE START IS OFFERED UNDER. An item reading that is behind the
    /// stored item starts nothing: the machine refuses the start and the
    /// refusal comes back as it is. An item that is not the binding's, and a
    /// binding that is not the turn's, are asked nothing. The twin: the
    /// current reading of the binding's own item starts.
    async fn attention_turn_is_offered_under_the_callers_own_readings<B: Bench>() {
        let bench = B::open(true).await;
        let (stale, binding) = goal(bench.service(), "the caller's readings").await;
        let (other_created, other_binding) = goal(bench.service(), "another goal").await;
        let item = move_item(bench.service(), &stale).await;
        // The other goal's item stands at the very revision the binding's
        // item does: nothing but its identity tells the two apart.
        let other_item = move_item(bench.service(), &other_created).await;
        assert_eq!(other_item.revision, item.revision);
        let runner = Runner::new(bench.store(), Then::Runs);

        let behind = start(&bench, &runner, &stale, &binding).await;
        assert!(
            matches!(
                behind,
                Ok(AttentionTurnStart::NotStarted(
                    AttentionTurnNotStarted::OfferRefused
                ))
            ),
            "expected the machine's refusal of a reading behind the item, got {behind:?}"
        );
        let not_its_item = start(&bench, &runner, &other_item, &binding).await;
        assert!(
            matches!(not_its_item, Err(AttentionTurnRefusal::NotTheBindingsItem)),
            "expected a refusal of another binding's item, got {not_its_item:?}"
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(
            record(&bench, &binding).await,
            Some(baselined_at(stale.revision))
        );

        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(runner.count(), 1);
        let started = started_unclaimed(item.revision, 1);
        assert_eq!(turn, started_turn(&binding, item.revision, 1));
        assert_eq!(record(&bench, &binding).await, Some(started));
        assert_eq!(
            record(&bench, &other_binding).await,
            Some(baselined_at(other_created.revision))
        );
    }

    /// A PAUSE DURING THE TURN. While its binding is paused nothing starts,
    /// and the turn that was running ends all the same: its end is recorded
    /// while the binding is paused, once. After the resume the next start is
    /// offered under the caller's reading of the binding: the reading from
    /// before the pause is behind and starts nothing, the current one starts.
    async fn attention_turn_is_offered_under_the_binding_as_it_is_read_now<B: Bench>() {
        let bench = B::open(true).await;
        let service = bench.service();
        let (item, binding) = goal(service, "a pause during the turn").await;
        let item = move_item(service, &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        let started = started_unclaimed(item.revision, 1);

        let paused = pause(service, &binding).await;
        assert_not_started(
            start(&bench, &runner, &item, &paused).await,
            &AttentionTurnNotStarted::NotActive,
        );
        let weighed = complete(&bench, &turn)
            .await
            .expect("the turn ends while its binding is paused");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: AttentionWeighingRecord::Weighed,
                ..started
            }
        );
        let again = complete(&bench, &turn).await;
        assert_completion_refused("the same end a second time", &again);
        assert_eq!(record(&bench, &binding).await, Some(weighed));

        let resumed = resume(service, &paused).await;
        assert_eq!(runner.count(), 1);

        // A start is offered under the caller's reading of the binding too.
        // The binding as it stood before the pause is behind and starts
        // nothing; the binding as it is read now starts the next owed turn.
        let moved = move_item(service, &item).await;
        let behind = start(&bench, &runner, &moved, &binding).await;
        assert!(
            matches!(
                behind,
                Ok(AttentionTurnStart::NotStarted(
                    AttentionTurnNotStarted::OfferRefused
                ))
            ),
            "expected the machine's refusal of a binding reading that is behind, got {behind:?}"
        );
        assert_eq!(runner.count(), 1);
        let next = handed_over(start(&bench, &runner, &moved, &resumed).await);
        assert_eq!(
            (next.item_revision(), next.offered_starts(), next.starts()),
            (moved.revision, 1, 2)
        );
        assert_eq!(runner.count(), 2);
    }

    /// THE CARRIER OVER A RESTART. The started turn's durable form is kept as
    /// text, the host restarts, and the turn read back from it is the turn
    /// that was handed over: it completes its own start, once.
    async fn attention_turn_read_back_from_its_carrier_completes_its_own_start<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a carrier over a restart").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        let started = started_unclaimed(item.revision, 1);

        // The form itself: a change to it is a change of version.
        let carrier = turn.carrier();
        assert_eq!(
            carrier,
            serde_json::json!({
                "version": 1,
                "attempt": {
                    "realm_id": "realm",
                    "namespace": "default",
                    "binding_id": binding.binding_id.as_str(),
                    "starts": 1,
                },
                "item_revision": item.revision,
            })
        );
        // The attempt alone is the identity, in the same form.
        assert_eq!(
            serde_json::to_value(turn.attempt()).expect("the attempt"),
            carrier["attempt"]
        );
        let kept = carrier.to_string();
        drop(runner);

        let bench = bench.restart();
        let read: serde_json::Value = serde_json::from_str(&kept).expect("the kept text");
        let read = StartedAttentionTurn::from_carrier(&read).expect("the carrier");
        assert_eq!(read, turn);

        assert_eq!(record(&bench, &binding).await, Some(started));

        let weighed = complete(&bench, &read)
            .await
            .expect("the turn's own completion, from its carrier");
        assert_eq!(
            weighed,
            AttentionWeighing {
                record: AttentionWeighingRecord::Weighed,
                ..started
            }
        );
        let again = complete(&bench, &read).await;
        assert_completion_refused("the carrier offered a second time", &again);
        assert_eq!(record(&bench, &binding).await, Some(weighed));
    }

    /// A started turn as a row makes one, with no store.
    fn a_started_turn() -> StartedAttentionTurn {
        StartedAttentionTurn {
            attempt: AttentionTurnAttempt {
                realm_id: "realm".to_string(),
                namespace: WorkNamespace::default(),
                binding_id: serde_json::from_value(serde_json::json!("attention_of_the_row"))
                    .expect("a binding id"),
                starts: 3,
            },
            item_revision: 7,
            earlier_incomplete_end_starts: None,
        }
    }

    /// A CARRIER OF ANOTHER VERSION. The version is read before anything
    /// else: a later version is refused as that, with the members this
    /// binary knows, with one it does not know and with one of them gone.
    /// Its twin: the same members under the known version are read.
    #[test]
    fn attention_turn_carrier_of_an_unknown_version_is_refused() {
        let turn = a_started_turn();
        let carrier = turn.carrier();
        assert_eq!(StartedAttentionTurn::from_carrier(&carrier), Ok(turn));

        let mut later = carrier.clone();
        later["version"] = serde_json::json!(2);
        assert_eq!(
            StartedAttentionTurn::from_carrier(&later),
            Err(AttentionTurnCarrierRefusal::UnknownVersion { found: 2 })
        );
        later["disposition"] = serde_json::json!("a member of a later version");
        later
            .as_object_mut()
            .expect("an object")
            .remove("item_revision");
        assert_eq!(
            StartedAttentionTurn::from_carrier(&later),
            Err(AttentionTurnCarrierRefusal::UnknownVersion { found: 2 })
        );

        let mut earlier = carrier;
        earlier["version"] = serde_json::json!(0);
        assert_eq!(
            StartedAttentionTurn::from_carrier(&earlier),
            Err(AttentionTurnCarrierRefusal::UnknownVersion { found: 0 })
        );
    }

    /// A CARRIER THAT IS NOT THE KNOWN FORM. No version, a version that is
    /// not a count, any one member missing, a member of another type, a
    /// member the version does not have, and a value that is no object at
    /// all (the members in order, as a list): each is refused and none is
    /// read as a turn.
    #[test]
    fn attention_turn_carrier_that_is_not_the_known_form_is_refused() {
        let carrier = a_started_turn().carrier();
        let mut cases: Vec<(String, serde_json::Value)> = Vec::new();
        for member in ["version", "attempt", "item_revision"] {
            let mut without = carrier.clone();
            without.as_object_mut().expect("an object").remove(member);
            cases.push((format!("without {member}"), without));
        }
        for member in ["realm_id", "namespace", "binding_id", "starts"] {
            let mut without = carrier.clone();
            without["attempt"]
                .as_object_mut()
                .expect("an object")
                .remove(member);
            cases.push((format!("without the attempt's {member}"), without));
        }
        for (member, value) in [
            ("version", serde_json::json!("1")),
            ("version", serde_json::json!(-1)),
            ("attempt", serde_json::json!("attention_of_the_row")),
            ("item_revision", serde_json::json!("7")),
            ("item_revision", serde_json::json!(-1)),
        ] {
            let mut other = carrier.clone();
            other[member] = value.clone();
            cases.push((format!("{member} as {value}"), other));
        }
        for (member, value) in [
            ("realm_id", serde_json::json!(1)),
            ("binding_id", serde_json::json!(null)),
            ("starts", serde_json::json!(3.5)),
            // An attempt names a start: the count after it is at least one.
            ("starts", serde_json::json!(0)),
        ] {
            let mut other = carrier.clone();
            other["attempt"][member] = value.clone();
            cases.push((format!("the attempt's {member} as {value}"), other));
        }
        let mut with_one_more = carrier.clone();
        with_one_more["disposition"] = serde_json::json!(1);
        cases.push((
            "a member the version does not have".to_string(),
            with_one_more,
        ));
        let mut attempt_with_one_more = carrier;
        attempt_with_one_more["attempt"]["offered_starts"] = serde_json::json!(2);
        cases.push((
            "an attempt with a member it does not have".to_string(),
            attempt_with_one_more,
        ));
        cases.push((
            "the members in order, as a list".to_string(),
            serde_json::json!([1, ["realm", "default", "attention_of_the_row", 3], 7]),
        ));
        cases.push(("null".to_string(), serde_json::Value::Null));
        cases.push(("a text".to_string(), serde_json::json!("a carrier")));

        for (case, value) in cases {
            let read = StartedAttentionTurn::from_carrier(&value);
            assert!(
                matches!(read, Err(AttentionTurnCarrierRefusal::Unreadable { .. })),
                "{case}: expected a refusal as unreadable, got {read:?}"
            );
        }
    }

    /// THE TURN'S END THROUGH THE SERVICE. A host holds a service, not a
    /// store: the carrier rides on the turn's overlay, is read back from it
    /// after a restart, and the service records the turn's end with the
    /// binding as it reads it then (the binding was paused and resumed
    /// meanwhile). A second end of the same turn is refused and changes
    /// nothing.
    async fn attention_turn_carried_on_its_overlay_is_completed_through_the_service<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "the turn's end through the service").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        let started = started_unclaimed(item.revision, 1);

        // The overlay keeps what it held beside the carrier.
        let mut overlay = meerkat_core::service::TurnToolOverlay::default();
        overlay
            .dispatch_context
            .insert("another.key".to_string(), serde_json::json!("kept"));
        let overlay = workgraph_attention_overlay_with_started_turn(overlay, &turn);
        assert_eq!(
            overlay.dispatch_context.get("another.key"),
            Some(&serde_json::json!("kept"))
        );
        assert_eq!(
            overlay
                .dispatch_context
                .get(WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY),
            Some(&turn.carrier())
        );
        let kept = serde_json::to_string(&overlay).expect("the overlay as text");
        drop(runner);

        let resumed = resume(bench.service(), &pause(bench.service(), &binding).await).await;
        assert_ne!(
            resumed.machine_state.revision,
            binding.machine_state.revision
        );
        let bench = bench.restart();
        let overlay: meerkat_core::service::TurnToolOverlay =
            serde_json::from_str(&kept).expect("the kept overlay");
        let read = workgraph_attention_started_turn_from_overlay(Some(&overlay))
            .expect("the carrier")
            .expect("a started turn");
        assert_eq!(read, turn);

        bench
            .service()
            .complete_attention_turn(&read)
            .await
            .expect("the turn's end");
        let weighed = AttentionWeighing {
            record: AttentionWeighingRecord::Weighed,
            ..started
        };
        assert_eq!(record(&bench, &binding).await, Some(weighed));

        let again = bench.service().complete_attention_turn(&read).await;
        assert!(
            matches!(again, Err(AttentionTurnRefusal::Refused { .. })),
            "expected the second end to be refused, got {again:?}"
        );
        assert_eq!(record(&bench, &binding).await, Some(weighed));
    }

    /// THE TURN'S END WHERE THERE IS NO LEDGER. A store without the ledger
    /// and a store this crate does not make refuse the end of a turn with
    /// the missing ledger; a turn of a realm the service is not scoped to is
    /// refused before the ledger is asked. Nothing is written.
    async fn attention_turn_is_not_completed_through_a_service_without_the_ledger<B: Bench>() {
        let bench = B::open(false).await;
        let (item, binding) = goal(bench.service(), "an end with no ledger").await;
        let minted = started_turn(&binding, item.revision, 1);
        let refused = bench.service().complete_attention_turn(&minted).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::NoLedger)),
            "expected the missing ledger, got {refused:?}"
        );

        let disabled = WorkGraphService::with_scope(
            Arc::new(crate::DisabledWorkGraphStore),
            "realm",
            WorkNamespace::default(),
        );
        let refused = disabled.complete_attention_turn(&minted).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::NoLedger)),
            "expected the missing ledger of a store with none, got {refused:?}"
        );

        let mut elsewhere = minted;
        elsewhere.attempt.realm_id = "elsewhere".to_string();
        bench.ensure_ledger().await;
        let refused = bench.service().complete_attention_turn(&elsewhere).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::Store(_))),
            "expected a refusal of a realm the service is not scoped to, got {refused:?}"
        );
        assert_eq!(record(&bench, &binding).await, None);
    }

    /// ONE KEY FOR ONE ATTEMPT. The key is made of the attempt alone: the
    /// same attempt read at two item revisions has one key, two attempts of
    /// one binding have two, and no two attempts share one whatever
    /// characters their realm and namespace hold.
    #[test]
    fn attention_attempt_continuation_key_is_one_per_attempt() {
        let turn = a_started_turn();
        let key = workgraph_attention_attempt_continuation_key(turn.attempt());
        assert_eq!(
            key,
            r#"workgraph_attention_start:["realm","default","attention_of_the_row",3]"#
        );

        // The same attempt, projected again after its item moved.
        let again = StartedAttentionTurn {
            item_revision: turn.item_revision + 5,
            ..turn.clone()
        };
        assert_eq!(
            workgraph_attention_attempt_continuation_key(again.attempt()),
            key
        );

        // The next attempt of the same binding.
        let mut next = turn.attempt().clone();
        next.starts += 1;
        assert_ne!(workgraph_attention_attempt_continuation_key(&next), key);

        // A separator inside a member moves no boundary.
        let mut one = turn.attempt().clone();
        one.realm_id = "a:b".to_string();
        one.namespace = serde_json::from_value(serde_json::json!("c")).expect("a namespace");
        let mut other = turn.attempt().clone();
        other.realm_id = "a".to_string();
        other.namespace = serde_json::from_value(serde_json::json!("b:c")).expect("a namespace");
        assert_ne!(
            workgraph_attention_attempt_continuation_key(&one),
            workgraph_attention_attempt_continuation_key(&other)
        );
    }

    // The executor withdraws the stale start after the verdict but before
    // the producer reads the attempt. No clock or scheduling assumptions.
    async fn later_write_survives_withdrawal_before_attempt_read<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "race to first dispatch").await;
        let item = move_item(bench.service(), &item).await;
        let store = bench.store();
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);

        // A duplicate hint at the same revision must not arm a retry.
        assert_eq!(
            assert_already_started(start(&bench, &runner, &item, &binding).await),
            Some(turn.clone())
        );
        assert!(runner.waiting.lock().expect("waiting bindings").is_empty());

        let moved = move_item(bench.service(), &item).await;
        let offer = super::BindingWithItsItem::checked(&moved, &binding)
            .expect("the binding still names the item")
            .offer(turn.starts(), HANDOVER_TARGET, true);
        let decision = store
            .decide_turn_start(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                offer,
            )
            .await
            .expect("the start decision");
        bench
            .service()
            .withdraw_attention_turn_start(&turn)
            .await
            .expect("withdraw the stale start");
        let outstanding =
            super::outstanding_after_decision(store.as_ref(), &binding, &decision, &runner)
                .await
                .expect("read the resolved attempt");
        assert_eq!(outstanding, None);
        assert_eq!(
            runner.waiting.lock().expect("waiting bindings").as_slice(),
            std::slice::from_ref(&binding.binding_id)
        );
        assert_eq!(runner.count(), 1);

        let next = handed_over(start(&bench, &runner, &moved, &binding).await);
        assert_eq!((next.item_revision(), next.starts()), (moved.revision, 2));
        complete(&bench, &next)
            .await
            .expect("complete the newer turn");
    }

    /// A START TAKEN BACK THROUGH THE SERVICE. A host that learns, typed,
    /// that a started turn did not run takes its start back: the record is
    /// no longer started, the count is spent, a second withdrawal and the
    /// turn's end are refused, and the next start is the second attempt. A
    /// store without the ledger refuses with the missing ledger.
    async fn attention_turn_start_is_withdrawn_through_the_service_once<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a start taken back").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);

        bench
            .service()
            .withdraw_attention_turn_start(&turn)
            .await
            .expect("the withdrawal of a turn that did not run");
        let withdrawn = record(&bench, &binding).await.expect("a record");
        assert_ne!(withdrawn.record, AttentionWeighingRecord::Started);
        assert_eq!(withdrawn.starts, 1, "the withdrawn start's count is spent");

        let again = bench.service().withdraw_attention_turn_start(&turn).await;
        assert!(
            matches!(again, Err(AttentionTurnRefusal::Refused { .. })),
            "expected the second withdrawal to be refused, got {again:?}"
        );
        let ended = bench.service().complete_attention_turn(&turn).await;
        assert!(
            matches!(ended, Err(AttentionTurnRefusal::Refused { .. })),
            "expected the end of a withdrawn start to be refused, got {ended:?}"
        );
        assert_eq!(record(&bench, &binding).await, Some(withdrawn));

        let second = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(second, started_turn(&binding, item.revision, 2));

        let bare = B::open(false).await;
        let (bare_item, bare_binding) = goal(bare.service(), "no ledger").await;
        let minted = started_turn(&bare_binding, bare_item.revision, 1);
        let refused = bare.service().withdraw_attention_turn_start(&minted).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::NoLedger)),
            "expected the missing ledger, got {refused:?}"
        );
    }

    /// STALE IS A TYPED ANSWER. A projection a turn carries is the binding's
    /// current one or it is stale, and the answer says which with what the
    /// store holds now. The older check keeps its refusal for a stale one.
    async fn attention_projection_is_told_current_or_stale_as_a_typed_answer<B: Bench>() {
        let bench = B::open(true).await;
        let service = bench.service();
        let (item, binding) = goal(service, "current or stale").await;
        let projected = service
            .attention_projection(AttentionProjectionRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the projection")
            .projection;
        let current = workgraph_attention_projection_currency(service, &projected)
            .await
            .expect("the answer");
        assert!(
            matches!(current, AttentionProjectionCurrency::Current),
            "expected current, got {current:?}"
        );
        crate::validate_workgraph_attention_projection_current(service, &projected)
            .await
            .expect("a current projection is valid");

        let moved = move_item(service, &item).await;
        let stale = workgraph_attention_projection_currency(service, &projected)
            .await
            .expect("the answer");
        match stale {
            AttentionProjectionCurrency::Stale { current } => {
                assert_eq!(current.item_revision, moved.revision);
                assert_eq!(current.binding_id, binding.binding_id);
            }
            AttentionProjectionCurrency::Current => panic!("expected stale after the item moved"),
        }
        let refused =
            crate::validate_workgraph_attention_projection_current(service, &projected).await;
        assert!(
            matches!(refused, Err(crate::WorkGraphError::InvalidTransition(_))),
            "the older check keeps its refusal, got {refused:?}"
        );
    }

    /// THE CARRIER ON AN OVERLAY. An overlay without the key, and no overlay,
    /// carry no started turn. A carrier of another version, or one that is
    /// not the known form, is a refusal: it is never read as "none".
    #[test]
    fn attention_turn_carrier_on_an_overlay_is_read_or_refused_never_dropped() {
        let turn = a_started_turn();
        assert_eq!(
            workgraph_attention_started_turn_from_overlay(None),
            Ok(None)
        );
        let bare = meerkat_core::service::TurnToolOverlay::default();
        assert_eq!(
            workgraph_attention_started_turn_from_overlay(Some(&bare)),
            Ok(None)
        );

        let carried = workgraph_attention_overlay_with_started_turn(bare.clone(), &turn);
        assert_eq!(
            workgraph_attention_started_turn_from_overlay(Some(&carried)),
            Ok(Some(turn.clone()))
        );

        let mut later = turn.carrier();
        later["version"] = serde_json::json!(2);
        let mut of_a_later_version = bare.clone();
        of_a_later_version.dispatch_context.insert(
            WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY.to_string(),
            later,
        );
        assert_eq!(
            workgraph_attention_started_turn_from_overlay(Some(&of_a_later_version)),
            Err(AttentionTurnCarrierRefusal::UnknownVersion { found: 2 })
        );

        let mut unreadable = bare;
        unreadable.dispatch_context.insert(
            WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY.to_string(),
            serde_json::json!("not a carrier"),
        );
        let read = workgraph_attention_started_turn_from_overlay(Some(&unreadable));
        assert!(
            matches!(read, Err(AttentionTurnCarrierRefusal::Unreadable { .. })),
            "expected a refusal as unreadable, got {read:?}"
        );
    }

    /// THE HOST HAS NOT OPTED IN. The switch is handed to the machine as the
    /// caller read it. While it is off the machine answers "opted out" for a
    /// record that is owed and for one whose start is outstanding alike:
    /// nothing is handed over and nothing is written, before and after a
    /// restart. Its twin: the same record, asked with the switch on, starts.
    async fn attention_turn_is_not_started_while_the_host_has_not_opted_in<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "the switch is off").await;
        let item = move_item(bench.service(), &item).await;
        let before = record(&bench, &binding).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start_with_the_switch(&bench, &runner, &item, &binding, false).await,
            &AttentionTurnNotStarted::OptedOut,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, before);
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start_with_the_switch(&bench, &runner, &item, &binding, false).await,
            &AttentionTurnNotStarted::OptedOut,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, before);

        // The twin: the switch on, the same record.
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(turn, started_turn(&binding, item.revision, 1));
        let started = record(&bench, &binding).await;

        // An outstanding start is not told while the switch is off either.
        assert_not_started(
            start_with_the_switch(&bench, &runner, &item, &binding, false).await,
            &AttentionTurnNotStarted::OptedOut,
        );
        assert_eq!(runner.count(), 1);
        assert_eq!(record(&bench, &binding).await, started);
    }

    /// A HAND-OVER THAT IS REFUSED AS NOT TAKEN. The start is recorded, and
    /// the admission answers in the hand-over's own call that it did not
    /// take the turn: exactly that start is withdrawn. The turn is owed again
    /// with its count spent, so the next start is the second attempt. Its
    /// twin is the hand-over that fails without saying so, which stays
    /// "started" (the row above).
    async fn attention_turn_whose_hand_over_is_refused_is_withdrawn_and_owed_again<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a refused hand-over").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Refuses);

        let first = started_turn(&binding, item.revision, 1);
        match start(&bench, &runner, &item, &binding).await {
            Ok(AttentionTurnStart::HandOverRefused {
                attempt,
                item_revision,
                error,
                withdrawal,
            }) => {
                assert_eq!(error, HandOverLost);
                assert_eq!(&attempt, first.attempt());
                assert_eq!(item_revision, item.revision);
                assert!(
                    withdrawal.is_ok(),
                    "expected the start to be withdrawn, got {withdrawal:?}"
                );
            }
            other => panic!("expected a refused hand-over, got {other:?}"),
        }
        // The hand-over saw its start recorded; the withdrawal came after.
        assert_eq!(
            runner.seen(),
            vec![(first.clone(), Some(started_unclaimed(item.revision, 1)))]
        );
        let withdrawn = record(&bench, &binding).await.expect("a record");
        assert_ne!(withdrawn.record, AttentionWeighingRecord::Started);
        assert_eq!(withdrawn.starts, 1, "the withdrawn start's count is spent");

        // The withdrawn start is no longer outstanding: its end completes
        // nothing.
        let late = complete(&bench, &first).await;
        assert_completion_refused("the end of a withdrawn start", &late);
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        let second = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(second, started_turn(&binding, item.revision, 2));
        assert_eq!(runner.count(), 1);
    }

    /// NOT OPTED IN, AND NO LEDGER. A host that has not opted in has no
    /// ledger. The machine still answers for the binding: "opted out", with
    /// nothing handed over, no ledger in the store before or after, also
    /// after a restart; a binding that is not active is told so. Its twin:
    /// the same store asked with the switch on answers with the missing
    /// ledger, which is the store's refusal and not the machine's verdict.
    async fn attention_turn_is_answered_opted_out_by_a_store_without_a_ledger<B: Bench>() {
        let bench = B::open(false).await;
        let (item, binding) = goal(bench.service(), "opted out, no ledger").await;
        let item = move_item(bench.service(), &item).await;
        assert!(!bench.has_ledger().await);
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start_with_the_switch(&bench, &runner, &item, &binding, false).await,
            &AttentionTurnNotStarted::OptedOut,
        );
        assert_eq!(runner.count(), 0);
        assert!(!bench.has_ledger().await, "the ask made no ledger");
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start_with_the_switch(&bench, &runner, &item, &binding, false).await,
            &AttentionTurnNotStarted::OptedOut,
        );
        let refused = start(&bench, &runner, &item, &binding).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::NoLedger)),
            "expected the missing ledger with the switch on, got {refused:?}"
        );

        let paused = pause(bench.service(), &binding).await;
        assert_not_started(
            start_with_the_switch(&bench, &runner, &item, &paused, false).await,
            &AttentionTurnNotStarted::NotActive,
        );
        assert_eq!(runner.count(), 0);
        assert!(!bench.has_ledger().await);
    }

    /// A mark that names no writer, as the store's own act, told as the
    /// caller's refusal: what the service passes on where the notice of a
    /// commit names nobody.
    async fn mark_naming_no_writer<B: Bench>(
        bench: &B,
        binding: &WorkAttentionBinding,
    ) -> Result<(), AttentionTurnRefusal> {
        bench
            .mark(binding)
            .await
            .map(|_| ())
            .map_err(AttentionTurnRefusal::from)
    }

    /// THE MARK THAT NAMES NO WRITER. A told write is marked before a start
    /// is asked for. The mark is taken where a turn is owed anyway and
    /// changes no verdict; on an outstanding start, on a record weighed at
    /// the item's revision and on a binding with no record it is the
    /// machine's typed refusal, and nothing is written; a store without the
    /// ledger refuses with the missing ledger.
    async fn attention_record_is_marked_unweighed_where_a_turn_is_owed<B: Bench>() {
        let bench = B::open(true).await;
        let service = bench.service();
        let (item, binding) = goal(service, "a told write").await;
        let runner = Runner::new(bench.store(), Then::Runs);

        // Baselined at the item's revision: nothing to reopen.
        let before = record(&bench, &binding).await;
        let refused = mark_naming_no_writer(&bench, &binding).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::Refused { .. })),
            "expected a refusal at an unchanged revision, got {refused:?}"
        );
        assert_eq!(record(&bench, &binding).await, before);

        // The item moved: the mark is taken, and the turn starts as it
        // would have without it.
        let item = move_item(service, &item).await;
        mark_naming_no_writer(&bench, &binding)
            .await
            .expect("the mark of a told write");
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(turn, started_turn(&binding, item.revision, 1));

        // A start is outstanding: no mark.
        let started = record(&bench, &binding).await;
        let refused = mark_naming_no_writer(&bench, &binding).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::Refused { .. })),
            "expected a refusal beside an outstanding start, got {refused:?}"
        );
        assert_eq!(record(&bench, &binding).await, started);

        let bare = B::open(false).await;
        let (_, bare_binding) = goal(bare.service(), "no ledger").await;
        let refused = mark_naming_no_writer(&bare, &bare_binding).await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::NoLedger)),
            "expected the missing ledger, got {refused:?}"
        );
    }

    /// A LEDGER NO WITNESS CARRIES. The ledger is made by a store that holds
    /// no witness, so it is closed: a turn that is owed is not started, the
    /// verdict says that continuity is not carried, nothing is handed over
    /// and nothing is written.
    async fn attention_turn_is_not_started_on_a_ledger_no_witness_carries<B: Bench>() {
        let bench = B::open_without_a_witness().await;
        let (item, binding) = goal(bench.service(), "no witness").await;
        let item = move_item(bench.service(), &item).await;
        let before = record(&bench, &binding).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::ContinuityNotCarried,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, before);
    }

    /// A PROCESS THAT HOLDS NO WITNESS. The ledger is enrolled and a turn is
    /// started by the store object that holds the witness. A second store
    /// object over the same file holds none: through it the turn's end and
    /// its withdrawal are refused typed, a start is not made, and the record
    /// stays started. The object that holds the witness then records the
    /// end.
    #[tokio::test]
    async fn attention_turn_is_not_ended_through_a_store_that_holds_no_witness() {
        let bench = Durable::open(true).await;
        let (item, binding) = goal(bench.service(), "a second process").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        let started = record(&bench, &binding).await;

        let other = Arc::new(
            SqliteWorkGraphStore::open(bench.dir.path().join("workgraph.sqlite")).expect("open"),
        );
        let ended = complete_attention_turn(other.as_ref(), &turn).await;
        assert!(
            matches!(ended, Err(AttentionTurnRefusal::WitnessNotHeld)),
            "expected the end to be refused without the witness, got {ended:?}"
        );
        let withdrawn = super::withdraw_attention_turn_start(other.as_ref(), &turn).await;
        assert!(
            matches!(withdrawn, Err(AttentionTurnRefusal::WitnessNotHeld)),
            "expected the withdrawal to be refused without the witness, got {withdrawn:?}"
        );
        let other_runner = Runner::new(other.clone(), Then::Runs);
        let moved = move_item(bench.service(), &item).await;
        let not_started = start_owed_attention_turn(
            other.as_ref(),
            &moved,
            &binding,
            HANDOVER_TARGET,
            true,
            &other_runner,
        )
        .await;
        assert!(
            matches!(
                not_started,
                Ok(AttentionTurnStart::NotStarted(_)) | Err(AttentionTurnRefusal::WitnessNotHeld)
            ),
            "expected no start without the witness, got {not_started:?}"
        );
        assert_eq!(other_runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, started);

        complete(&bench, &turn)
            .await
            .expect("the end through the store that holds the witness");
    }

    /// A STORE WRITTEN PAST THE LEDGER. The witness carries the ledger and a
    /// writer that knows no ledger wrote to the store: a turn that is owed
    /// is not started and the answer names that cause, not "continuity not
    /// carried"; the end and the withdrawal of a turn started before the
    /// write are refused with the same cause; nothing more is handed over.
    #[tokio::test]
    async fn attention_turn_is_not_started_on_a_store_written_past_the_ledger() {
        let bench = Durable::open(true).await;
        let (owed_item, owed) = goal(bench.service(), "owed a turn").await;
        let owed_item = move_item(bench.service(), &owed_item).await;
        let (item, binding) = goal(bench.service(), "started before the write").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(runner.count(), 1);

        // A second store object over the same file that holds no witness
        // and was built for no host: the handle of a writer that knows no
        // ledger.
        let other = WorkGraphService::with_scope(
            Arc::new(
                SqliteWorkGraphStore::open(bench.dir.path().join("workgraph.sqlite"))
                    .expect("open"),
            ),
            "realm",
            WorkNamespace::default(),
        );
        let owed_item = move_item(&other, &owed_item).await;

        assert_not_started(
            start(&bench, &runner, &owed_item, &owed).await,
            &AttentionTurnNotStarted::StoreWrittenPastTheLedger,
        );
        let ended = complete(&bench, &turn).await;
        assert!(
            matches!(ended, Err(AttentionTurnRefusal::StoreWrittenPastTheLedger)),
            "expected the end to be refused with the cause, got {ended:?}"
        );
        let withdrawn = super::withdraw_attention_turn_start(bench.store().as_ref(), &turn).await;
        assert!(
            matches!(
                withdrawn,
                Err(AttentionTurnRefusal::StoreWrittenPastTheLedger)
            ),
            "expected the withdrawal to be refused with the cause, got {withdrawn:?}"
        );
        assert_eq!(runner.count(), 1, "nothing more is handed over");
    }

    on_both_stores!(
        attention_record_is_marked_unweighed_where_a_turn_is_owed,
        attention_turn_is_not_started_on_a_ledger_no_witness_carries,
        later_write_survives_withdrawal_before_attempt_read,
        attention_turn_start_is_withdrawn_through_the_service_once,
        attention_projection_is_told_current_or_stale_as_a_typed_answer,
        attention_turn_is_answered_opted_out_by_a_store_without_a_ledger,
        attention_turn_is_not_started_while_the_host_has_not_opted_in,
        attention_turn_whose_hand_over_is_refused_is_withdrawn_and_owed_again,
        attention_turn_carried_on_its_overlay_is_completed_through_the_service,
        attention_turn_is_not_completed_through_a_service_without_the_ledger,
        attention_turn_read_back_from_its_carrier_completes_its_own_start,
        attention_turn_is_recorded_then_handed_over_then_completed_and_the_next_starts_once,
        attention_turn_started_before_a_restart_is_not_started_again,
        attention_turn_whose_hand_over_fails_stays_started_and_is_not_replayed,
        attention_turn_cut_off_between_the_record_and_the_run_is_not_replayed,
        attention_completion_of_an_earlier_start_completes_nothing,
        attention_binding_reassigned_beside_an_outstanding_start_starts_nothing,
        attention_turn_is_not_started_beside_another_owners_claim,
        attention_turn_is_not_started_on_the_targets_lapsed_claim,
        attention_turn_is_not_started_by_a_store_without_the_ledger,
        attention_turn_is_not_started_from_an_untrusted_record,
        attention_turn_is_not_started_for_a_binding_with_no_record,
        attention_turn_is_offered_under_the_callers_own_readings,
        attention_turn_is_offered_under_the_binding_as_it_is_read_now,
    );

    /// THE TARGET OF A SESSION. A session's hand-over target is its id as
    /// text, one target per session: the value a start is recorded for and
    /// the value a later ask about that session's turn offers.
    #[test]
    fn attention_handover_target_of_a_session_is_its_id() {
        let session = meerkat_core::SessionId::new();
        let other = meerkat_core::SessionId::new();
        assert_eq!(
            workgraph_attention_session_handover_target(&session),
            session.to_string()
        );
        assert_ne!(
            workgraph_attention_session_handover_target(&session),
            workgraph_attention_session_handover_target(&other)
        );
    }

    // --- a second hand-over, as the rows reach it ---

    const STATED: AttentionTurnHandOverDeduplication =
        AttentionTurnHandOverDeduplication::DurableForTheTarget;
    const NOT_STATED: AttentionTurnHandOverDeduplication =
        AttentionTurnHandOverDeduplication::NotStated;

    type HandedOverAgain = Result<AttentionTurnHandOverAgain<HandOverLost>, AttentionTurnRefusal>;

    /// A second hand-over of `attempt` to `target` with the switch on.
    async fn hand_over_again<B: Bench>(
        bench: &B,
        runner: &Runner<B::Store>,
        attempt: &AttentionTurnAttempt,
        target: &str,
        deduplication: AttentionTurnHandOverDeduplication,
    ) -> HandedOverAgain {
        hand_over_attention_turn_again(
            bench.store().as_ref(),
            attempt,
            target,
            deduplication,
            true,
            runner,
        )
        .await
    }

    /// Nothing was handed over again, and the answer is `verdict`.
    fn assert_not_handed_over_again(
        case: &str,
        outcome: HandedOverAgain,
        verdict: AttentionTurnNotHandedOverAgain,
    ) {
        match outcome {
            Ok(AttentionTurnHandOverAgain::NotHandedOver(answer)) => {
                assert_eq!(answer, verdict, "{case}");
            }
            other => panic!("{case}: expected nothing handed over with {verdict:?}, got {other:?}"),
        }
    }

    /// A turn started under its target's claim whose hand-over failed
    /// without saying whether the turn was taken: the item, the binding and
    /// the attempt the record stays started at.
    async fn start_with_a_lost_hand_over<B: Bench>(
        bench: &B,
        title: &str,
    ) -> (WorkItem, WorkAttentionBinding, AttentionTurnAttempt) {
        let service = bench.service();
        let (item, binding) = goal(service, title).await;
        let item = claim(
            service,
            &item,
            target_owner(&binding),
            Some(Utc::now() + Duration::hours(1)),
        )
        .await;
        let lost = Runner::new(bench.store(), Then::Fails);
        let attempt = match start(bench, &lost, &item, &binding).await {
            Ok(AttentionTurnStart::HandOverFailed {
                attempt,
                item_revision,
                ..
            }) => {
                assert_eq!(item_revision, item.revision);
                attempt
            }
            other => panic!("expected a start whose hand-over failed, got {other:?}"),
        };
        assert_eq!(lost.count(), 1);
        (item, binding, attempt)
    }

    /// HANDED OVER AGAIN ONLY ON THE MACHINE'S WORD. A start is recorded and
    /// its hand-over fails without saying whether the turn was taken. After
    /// a restart the same attempt is offered again: with nothing stated
    /// about the target, to another target, under another count and with
    /// the host's switch off the machine says no, each with its own answer,
    /// and nothing is handed over. With the same target and a stated
    /// de-duplication it says "hand over again": the hand-over is called
    /// once with the same attempt at the revision of its start, no start is
    /// recorded, and the end of that turn is taken. After the end the
    /// attempt is no longer the record's.
    async fn attention_turn_is_handed_over_again_only_on_the_machines_word<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding, attempt) =
            start_with_a_lost_hand_over(&bench, "handed over again").await;
        let started = record(&bench, &binding).await;
        assert_eq!(
            started.map(|weighing| (weighing.record, weighing.starts)),
            Some((AttentionWeighingRecord::Started, 1))
        );

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_handed_over_again(
            "nothing stated",
            hand_over_again(&bench, &runner, &attempt, HANDOVER_TARGET, NOT_STATED).await,
            AttentionTurnNotHandedOverAgain::DoNotResubmit,
        );
        assert_not_handed_over_again(
            "another target",
            hand_over_again(&bench, &runner, &attempt, "another-session", STATED).await,
            AttentionTurnNotHandedOverAgain::AnotherTarget,
        );
        let another_count = AttentionTurnAttempt {
            starts: attempt.starts + 1,
            ..attempt.clone()
        };
        assert_not_handed_over_again(
            "another count",
            hand_over_again(&bench, &runner, &another_count, HANDOVER_TARGET, STATED).await,
            AttentionTurnNotHandedOverAgain::NotThisAttempt,
        );
        assert_not_handed_over_again(
            "the switch off",
            hand_over_attention_turn_again(
                bench.store().as_ref(),
                &attempt,
                HANDOVER_TARGET,
                STATED,
                false,
                &runner,
            )
            .await,
            AttentionTurnNotHandedOverAgain::Closed,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, started);

        let again = match hand_over_again(&bench, &runner, &attempt, HANDOVER_TARGET, STATED).await
        {
            Ok(AttentionTurnHandOverAgain::HandedOver(turn)) => turn,
            other => panic!("expected the turn handed over again, got {other:?}"),
        };
        assert_eq!(again.attempt(), &attempt);
        assert_eq!(again.item_revision(), item.revision);
        // The hand-over read the same record: no start was recorded for it.
        assert_eq!(runner.seen(), vec![(again.clone(), started)]);
        assert_eq!(record(&bench, &binding).await, started);

        complete(&bench, &again)
            .await
            .expect("the end of the turn that was handed over again");
        assert_not_handed_over_again(
            "after the end",
            hand_over_again(&bench, &runner, &attempt, HANDOVER_TARGET, STATED).await,
            AttentionTurnNotHandedOverAgain::NotThisAttempt,
        );
        assert_eq!(runner.count(), 1);
    }

    /// NOT BESIDE A LOST CLAIM. The turn was started under its target's
    /// claim. Once the target released the item, and while another owner
    /// holds it, the same attempt is not handed over again whatever is
    /// stated: the answer is "claim lost", nothing is handed over and the
    /// record stays started, before and after a restart.
    async fn attention_turn_is_not_handed_over_again_beside_a_lost_claim<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding, attempt) = start_with_a_lost_hand_over(&bench, "a lost claim").await;
        let started = record(&bench, &binding).await;
        let runner = Runner::new(bench.store(), Then::Runs);

        let item = release(bench.service(), &item).await;
        assert_not_handed_over_again(
            "released",
            hand_over_again(&bench, &runner, &attempt, HANDOVER_TARGET, STATED).await,
            AttentionTurnNotHandedOverAgain::ClaimLost,
        );
        let another = WorkOwner::new(WorkOwnerKey::agent("another").expect("owner key"));
        claim(bench.service(), &item, another, None).await;
        assert_not_handed_over_again(
            "another owner",
            hand_over_again(&bench, &runner, &attempt, HANDOVER_TARGET, STATED).await,
            AttentionTurnNotHandedOverAgain::ClaimLost,
        );
        assert_eq!(runner.count(), 0);
        drop(runner);

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_handed_over_again(
            "another owner, after a restart",
            hand_over_again(&bench, &runner, &attempt, HANDOVER_TARGET, STATED).await,
            AttentionTurnNotHandedOverAgain::ClaimLost,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, started);
    }

    /// A SECOND HAND-OVER TAKES NOTHING BACK. The machine allows the second
    /// hand-over and the hand-over answers that it did not take the turn,
    /// or fails. Neither says anything of the first hand-over, which may
    /// have arrived: the start is not withdrawn, the record stays started
    /// under the same count, and the same attempt may be offered again.
    async fn attention_turn_start_is_not_withdrawn_by_a_refused_second_hand_over<B: Bench>() {
        let bench = B::open(true).await;
        let (_, binding, attempt) = start_with_a_lost_hand_over(&bench, "a refused second").await;
        let started = record(&bench, &binding).await;

        let refusing = Runner::new(bench.store(), Then::Refuses);
        let refused = hand_over_again(&bench, &refusing, &attempt, HANDOVER_TARGET, STATED).await;
        assert!(
            matches!(
                refused,
                Ok(AttentionTurnHandOverAgain::HandOverRefused {
                    error: HandOverLost
                })
            ),
            "expected the refused second hand-over, got {refused:?}"
        );
        assert_eq!(refusing.count(), 1);
        assert_eq!(record(&bench, &binding).await, started);

        let failing = Runner::new(bench.store(), Then::Fails);
        let failed = hand_over_again(&bench, &failing, &attempt, HANDOVER_TARGET, STATED).await;
        assert!(
            matches!(
                failed,
                Ok(AttentionTurnHandOverAgain::HandOverFailed {
                    error: HandOverLost
                })
            ),
            "expected the failed second hand-over, got {failed:?}"
        );
        assert_eq!(failing.count(), 1);
        assert_eq!(record(&bench, &binding).await, started);

        let runner = Runner::new(bench.store(), Then::Runs);
        assert!(matches!(
            hand_over_again(&bench, &runner, &attempt, HANDOVER_TARGET, STATED).await,
            Ok(AttentionTurnHandOverAgain::HandedOver(_))
        ));
        assert_eq!(runner.count(), 1);
    }

    /// NOT THROUGH A STORE THAT HOLDS NO WITNESS. The ledger is enrolled
    /// and the start was recorded by the store object that holds the
    /// witness. Through a second store object over the same file, which
    /// holds none, the ask is refused typed and nothing is handed over.
    #[tokio::test]
    async fn attention_turn_is_not_handed_over_again_through_a_store_that_holds_no_witness() {
        let bench = Durable::open(true).await;
        let (_, binding, attempt) = start_with_a_lost_hand_over(&bench, "a second process").await;
        let started = record(&bench, &binding).await;

        let other = Arc::new(
            SqliteWorkGraphStore::open(bench.dir.path().join("workgraph.sqlite")).expect("open"),
        );
        let runner = Runner::new(other.clone(), Then::Runs);
        let asked = hand_over_attention_turn_again(
            other.as_ref(),
            &attempt,
            HANDOVER_TARGET,
            STATED,
            true,
            &runner,
        )
        .await;
        assert!(
            matches!(asked, Err(AttentionTurnRefusal::WitnessNotHeld)),
            "expected the ask to be refused without the witness, got {asked:?}"
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, started);
    }

    /// AN END ON A LEDGER THAT IS NOT CARRIED. A turn is started and handed
    /// over. The store's file is then opened by a host whose witness never
    /// saw the ledger: continuity is not carried. The turn's end and its
    /// withdrawal are refused typed and write nothing, and the record stays
    /// started.
    #[tokio::test]
    async fn attention_turn_is_not_ended_on_a_ledger_that_is_not_carried() {
        let bench = Durable::open(true).await;
        let (item, binding) = goal(bench.service(), "not carried").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        let started = record(&bench, &binding).await;
        drop(runner);

        let Durable {
            dir,
            store,
            service,
            ..
        } = bench;
        drop(service);
        drop(store);
        let bench = Durable::over(dir, Arc::new(KeptWitness::default()));
        let ended = complete(&bench, &turn).await;
        assert!(
            matches!(ended, Err(AttentionTurnRefusal::Refused { .. })),
            "expected the end to be refused on a ledger that is not carried, got {ended:?}"
        );
        let withdrawn = super::withdraw_attention_turn_start(bench.store().as_ref(), &turn).await;
        assert!(
            matches!(withdrawn, Err(AttentionTurnRefusal::Refused { .. })),
            "expected the withdrawal to be refused on a ledger that is not carried, got {withdrawn:?}"
        );
        assert_eq!(record(&bench, &binding).await, started);
    }

    on_both_stores!(
        attention_turn_is_handed_over_again_only_on_the_machines_word,
        attention_turn_is_not_handed_over_again_beside_a_lost_claim,
        attention_turn_start_is_not_withdrawn_by_a_refused_second_hand_over,
    );

    // --- the end of a run that did not complete ---

    /// The end of a run that left a stage attempt behind and no completion,
    /// as its caller read it for the turn's own input.
    const ENDED_AFTER_A_STAGE: AttentionTurnRunEnd = AttentionTurnRunEnd {
        terminal: AttentionTurnRunTerminal::EndedWithoutCompleting,
        stage_attempts: 1,
        receipt_names_the_start: true,
    };

    /// The machine refused the end, and nothing else is the matter.
    fn assert_end_refused(
        case: &str,
        answer: &Result<AttentionTurnEndRecorded, AttentionTurnRefusal>,
    ) {
        assert!(
            matches!(answer, Err(AttentionTurnRefusal::Refused { .. })),
            "{case}: expected the machine's refusal, got {answer:?}"
        );
    }

    /// A RUN THAT ENDED INCOMPLETE. The turn's input ended without a
    /// completed run after a stage attempt. Facts that do not say so for
    /// this very start write nothing: no record of the input, a completed
    /// run, a record of another input, another start. With them the record
    /// reads "ended incomplete" and the old start is over: a second end, a
    /// completion and a withdrawal of it are refused, and it is never
    /// handed over again, whatever de-duplication is stated. Nothing starts
    /// while the item only moves, before and after a restart. Once a write
    /// by another is marked, one turn starts under the next count, and that
    /// turn says that the start before it ended incomplete: in itself, in
    /// its carrier, and when it is read back from the record.
    async fn attention_turn_that_ended_incomplete_is_closed_and_the_next_turn_says_so<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a run that ended incomplete").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(turn.earlier_incomplete_end_starts(), None);
        assert!(
            turn.carrier()
                .get("earlier_incomplete_end_starts")
                .is_none()
        );
        let started = record(&bench, &binding).await;

        let another_start = started_turn(&binding, item.revision, 2);
        for (case, of, facts) in [
            (
                "no record of the input",
                &turn,
                AttentionTurnRunEnd::none_on_record(),
            ),
            (
                "a completed run",
                &turn,
                AttentionTurnRunEnd {
                    terminal: AttentionTurnRunTerminal::Completed,
                    ..ENDED_AFTER_A_STAGE
                },
            ),
            (
                "a record of another input",
                &turn,
                AttentionTurnRunEnd {
                    receipt_names_the_start: false,
                    ..ENDED_AFTER_A_STAGE
                },
            ),
            ("another start", &another_start, ENDED_AFTER_A_STAGE),
        ] {
            let refused = bench.service().record_attention_turn_ended(of, facts).await;
            assert_end_refused(case, &refused);
            assert_eq!(
                record(&bench, &binding).await,
                started,
                "{case}: nothing is written"
            );
        }

        assert_eq!(
            bench
                .service()
                .record_attention_turn_ended(&turn, ENDED_AFTER_A_STAGE)
                .await
                .expect("the incomplete end"),
            AttentionTurnEndRecorded::EndedIncomplete
        );
        let ended = record(&bench, &binding).await.expect("a record");
        assert_eq!(
            (ended.record, ended.starts, ended.incomplete_end_starts),
            (AttentionWeighingRecord::EndedIncomplete, 1, 1)
        );

        // The old start is over.
        assert_end_refused(
            "the same end again",
            &bench
                .service()
                .record_attention_turn_ended(&turn, ENDED_AFTER_A_STAGE)
                .await,
        );
        let completed = bench.service().complete_attention_turn(&turn).await;
        assert!(
            matches!(completed, Err(AttentionTurnRefusal::Refused { .. })),
            "expected the completion of an ended start to be refused, got {completed:?}"
        );
        let withdrawn = bench.service().withdraw_attention_turn_start(&turn).await;
        assert!(
            matches!(withdrawn, Err(AttentionTurnRefusal::Refused { .. })),
            "expected the withdrawal of an ended start to be refused, got {withdrawn:?}"
        );
        for deduplication in [STATED, NOT_STATED] {
            assert_not_handed_over_again(
                "an ended start",
                hand_over_again(
                    &bench,
                    &runner,
                    turn.attempt(),
                    HANDOVER_TARGET,
                    deduplication,
                )
                .await,
                AttentionTurnNotHandedOverAgain::NotThisAttempt,
            );
        }
        assert_eq!(record(&bench, &binding).await, Some(ended));

        // Nothing starts, also when the item moves, also after a restart.
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::EndedIncomplete,
        );
        let item = move_item(bench.service(), &item).await;
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::EndedIncomplete,
        );
        assert_eq!(runner.count(), 1);
        drop(runner);
        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::EndedIncomplete,
        );
        assert_eq!(runner.count(), 0);
        assert_eq!(record(&bench, &binding).await, Some(ended));

        // A mark that names no writer does not open the record.
        let unnamed = mark_naming_no_writer(&bench, &binding).await;
        assert!(
            matches!(unnamed, Err(AttentionTurnRefusal::Refused { .. })),
            "expected a mark that names no writer to be refused, got {unnamed:?}"
        );
        assert_eq!(record(&bench, &binding).await, Some(ended));
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::EndedIncomplete,
        );
        assert_eq!(runner.count(), 0);

        // A write by a named other than the pursuer is marked, once: one
        // turn, under the next count, and it says what came before it. The
        // writer is handed in by the row, as the store's typed value.
        let by_a_named_other = || AttentionWriteAttribution::AnotherThanAPursuer {
            writer: AttentionWriter::Member(
                WorkOwnerKey::agent("another-writer").expect("owner key"),
            ),
        };
        bench
            .store()
            .mark_unweighed(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                binding.machine_state.revision,
                by_a_named_other(),
            )
            .await
            .expect("the mark of a named other's write");
        let again = bench
            .store()
            .mark_unweighed(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                binding.machine_state.revision,
                by_a_named_other(),
            )
            .await;
        assert!(
            matches!(again, Err(AttentionLedgerError::Refused { .. })),
            "expected the same mark a second time to be refused, got {again:?}"
        );
        let next = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(
            (
                next.starts(),
                next.item_revision(),
                next.earlier_incomplete_end_starts()
            ),
            (2, item.revision, Some(1))
        );
        assert_eq!(
            next.carrier().get("earlier_incomplete_end_starts"),
            Some(&serde_json::json!(1))
        );
        assert_eq!(
            StartedAttentionTurn::from_carrier(&next.carrier()),
            Ok(next.clone())
        );
        assert_eq!(
            assert_already_started(start(&bench, &runner, &item, &binding).await),
            Some(next.clone()),
            "the outstanding start, read back from the record, says it too"
        );
        assert_eq!(runner.count(), 1);

        // The later turn completes, and the record keeps the fact.
        bench
            .service()
            .complete_attention_turn(&next)
            .await
            .expect("the later turn's completion");
        let weighed = record(&bench, &binding).await.expect("a record");
        assert_eq!(
            (
                weighed.record,
                weighed.starts,
                weighed.incomplete_end_starts
            ),
            (AttentionWeighingRecord::Weighed, 2, 1)
        );
    }

    /// AN INPUT THAT WAS NEVER STAGED. The turn's input ended without a
    /// completed run and the runtime counts no stage attempt for it: the
    /// machine leaves what a withdrawal leaves, and the turn is owed again
    /// under the next count, with nothing said of an incomplete end. A
    /// store without the ledger refuses with the missing ledger.
    async fn attention_turn_whose_input_was_never_staged_is_owed_again<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "an input that was never staged").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(&bench, &runner, &item, &binding).await);

        assert_eq!(
            bench
                .service()
                .record_attention_turn_ended(
                    &turn,
                    AttentionTurnRunEnd {
                        stage_attempts: 0,
                        ..ENDED_AFTER_A_STAGE
                    },
                )
                .await
                .expect("the end of a run that was never staged"),
            AttentionTurnEndRecorded::NeverStaged
        );
        let left = record(&bench, &binding).await.expect("a record");
        assert_eq!(
            (left.record, left.starts, left.incomplete_end_starts),
            (AttentionWeighingRecord::NeverWeighed, 1, 0)
        );

        let second = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(second, started_turn(&binding, item.revision, 2));
        assert_eq!(second.earlier_incomplete_end_starts(), None);

        let bare = B::open(false).await;
        let (bare_item, bare_binding) = goal(bare.service(), "no ledger").await;
        let minted = started_turn(&bare_binding, bare_item.revision, 1);
        let refused = bare
            .service()
            .record_attention_turn_ended(&minted, ENDED_AFTER_A_STAGE)
            .await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::NoLedger)),
            "expected the missing ledger, got {refused:?}"
        );
    }

    /// A LATER START THAT WAS NEVER STAGED, UNDER AN EARLIER INCOMPLETE END.
    /// The first start ended incomplete and nobody acknowledged it; a named
    /// other's write is marked and one turn starts for it under the next
    /// count. That turn's input ends without a stage attempt: the start is
    /// taken back, and the record reads again what the start was made over,
    /// ended incomplete under the FIRST start's count, not never weighed.
    /// The answer says so and settles the start. The named writer's mark
    /// still stands, so its turn starts again under the next count; when
    /// that one ends after a stage, the answer is this start's own
    /// incomplete end and the marker counts it.
    async fn attention_turn_never_staged_under_an_earlier_incomplete_end_goes_back_to_it<
        B: Bench,
    >() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a later start that was never staged").await;
        let item = move_item(bench.service(), &item).await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let first = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(
            bench
                .service()
                .record_attention_turn_ended(&first, ENDED_AFTER_A_STAGE)
                .await
                .expect("the incomplete end"),
            AttentionTurnEndRecorded::EndedIncomplete
        );
        // The named other's write: the item moves past the revision the
        // first start was made at, and the write is marked.
        let item = move_item(bench.service(), &item).await;
        bench
            .store()
            .mark_unweighed(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                binding.machine_state.revision,
                AttentionWriteAttribution::AnotherThanAPursuer {
                    writer: AttentionWriter::Member(
                        WorkOwnerKey::agent("another-writer").expect("owner key"),
                    ),
                },
            )
            .await
            .expect("the mark of a named other's write");
        let second = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(
            (second.starts(), second.earlier_incomplete_end_starts()),
            (2, Some(1))
        );

        let answer = bench
            .service()
            .record_attention_turn_ended(
                &second,
                AttentionTurnRunEnd {
                    stage_attempts: 0,
                    ..ENDED_AFTER_A_STAGE
                },
            )
            .await
            .expect("the end of a later start that was never staged");
        assert_eq!(
            answer,
            AttentionTurnEndRecorded::NeverStagedUnderAnEarlierIncompleteEnd
        );
        assert!(answer.settles_the_start());
        let back = record(&bench, &binding).await.expect("a record");
        assert_eq!(
            (back.record, back.starts, back.incomplete_end_starts),
            (AttentionWeighingRecord::EndedIncomplete, 2, 1),
            "the record is back at the first start's incomplete end"
        );

        // The named writer's mark still stands: its turn starts again.
        let third = handed_over(start(&bench, &runner, &item, &binding).await);
        assert_eq!(
            (third.starts(), third.earlier_incomplete_end_starts()),
            (3, Some(1))
        );
        let answer = bench
            .service()
            .record_attention_turn_ended(&third, ENDED_AFTER_A_STAGE)
            .await
            .expect("the third start's incomplete end");
        assert_eq!(answer, AttentionTurnEndRecorded::EndedIncomplete);
        assert!(answer.settles_the_start());
        let ended = record(&bench, &binding).await.expect("a record");
        assert_eq!(
            (ended.record, ended.starts, ended.incomplete_end_starts),
            (AttentionWeighingRecord::EndedIncomplete, 3, 3),
            "the marker counts the start that ended incomplete last"
        );
        assert_not_started(
            start(&bench, &runner, &item, &binding).await,
            &AttentionTurnNotStarted::EndedIncomplete,
        );
        assert_eq!(runner.count(), 3);
    }

    /// WHAT AN ACCEPTED END IS TOLD AS, record by record (a table over the
    /// mapping, hand-made records), which answers settle the start, and the
    /// acknowledgment's own refusal. A record that reads ended incomplete
    /// is this start's incomplete end only when its marker counts this
    /// start; under an earlier count the start was taken back to it.
    #[test]
    fn attention_end_answers_read_the_record_and_the_markers_count() {
        use AttentionTurnEndRecorded as Told;
        use AttentionWeighingRecord as Record;

        let this_start = 2;
        for (record, marker, told) in [
            (Record::EndedIncomplete, 2, Told::EndedIncomplete),
            (
                Record::EndedIncomplete,
                1,
                Told::NeverStagedUnderAnEarlierIncompleteEnd,
            ),
            (Record::NeverWeighed, 0, Told::NeverStaged),
            (
                Record::Baselined,
                1,
                Told::NeverStagedUnderAnEarlierIncompleteEnd,
            ),
            (
                Record::Weighed,
                1,
                Told::NeverStagedUnderAnEarlierIncompleteEnd,
            ),
            (Record::NoRecord, 0, Told::RecordedOtherwise),
            (Record::Started, 1, Told::RecordedOtherwise),
            (Record::Unresolved, 0, Told::RecordedOtherwise),
        ] {
            assert_eq!(
                super::end_as_recorded(record, marker, this_start),
                told,
                "{record:?} with the marker at {marker}"
            );
        }
        for (told, settled) in [
            (Told::EndedIncomplete, true),
            (Told::NeverStaged, true),
            (Told::NeverStagedUnderAnEarlierIncompleteEnd, true),
            (Told::RecordedOtherwise, false),
        ] {
            assert_eq!(told.settles_the_start(), settled, "{told:?}");
        }

        let refusal =
            AttentionTurnRefusal::from(AttentionLedgerError::AcknowledgmentAwaitsALaterStart {
                outstanding_starts: 2,
            });
        assert!(
            matches!(
                refusal,
                AttentionTurnRefusal::AcknowledgmentAwaitsALaterStart {
                    outstanding_starts: 2
                }
            ),
            "the acknowledgment's refusal keeps its own member, got {refusal:?}"
        );

        // A commit whose outcome is not known is told as itself, with
        // the store's detail: never as a store failure.
        let not_known = AttentionTurnRefusal::from(AttentionLedgerError::CommitNotKnown {
            detail: "the commit call failed".to_string(),
        });
        assert!(
            matches!(
                &not_known,
                AttentionTurnRefusal::CommitNotKnown { detail } if detail == "the commit call failed"
            ),
            "a commit that is not known keeps its own member, got {not_known:?}"
        );
    }

    /// A START WHOSE COMMIT IS NOT KNOWN. The ledger's commit call of the
    /// start fails, on the durable store, both ways a commit call can fail:
    /// before anything is committed, and after the transaction committed.
    /// The caller cannot tell the two apart, and the start entry answers the
    /// one refusal that says so, with nothing handed over. The next offer is
    /// the machine's decision from the record: where nothing was committed
    /// the turn starts once and is handed over once; where the start was
    /// committed the offer answers the outstanding start and nothing starts
    /// twice.
    #[tokio::test]
    async fn attention_turn_start_whose_commit_is_not_known_hands_nothing_over_and_starts_once() {
        use crate::store::{
            ForcedCommitFailure, fail_the_next_ledger_commit_call,
            forced_ledger_commit_failure_is_spent,
        };

        for how in [
            ForcedCommitFailure::BeforeItCommits,
            ForcedCommitFailure::AfterItCommitted,
        ] {
            let bench = Durable::open(true).await;
            let (item, binding) = goal(bench.service(), "a start whose commit is not known").await;
            let item = move_item(bench.service(), &item).await;
            let runner = Runner::new(bench.store(), Then::Runs);

            fail_the_next_ledger_commit_call(how);
            let answer = start(&bench, &runner, &item, &binding).await;
            assert!(
                forced_ledger_commit_failure_is_spent(),
                "{how:?}: the start's own commit call took the failure"
            );
            assert!(
                matches!(answer, Err(AttentionTurnRefusal::CommitNotKnown { .. })),
                "{how:?}: expected the commit that is not known, got {answer:?}"
            );
            assert_eq!(
                runner.count(),
                0,
                "{how:?}: nothing is handed over on that answer"
            );

            match how {
                ForcedCommitFailure::BeforeItCommits => {
                    let turn = handed_over(start(&bench, &runner, &item, &binding).await);
                    assert_eq!(turn, started_turn(&binding, item.revision, 1));
                    assert_eq!(runner.count(), 1, "the turn starts once");
                }
                ForcedCommitFailure::AfterItCommitted => {
                    assert_eq!(
                        assert_already_started(start(&bench, &runner, &item, &binding).await),
                        Some(started_turn(&binding, item.revision, 1)),
                        "the committed start is answered as outstanding"
                    );
                    assert_eq!(runner.count(), 0, "and nothing starts twice");
                }
            }
            let recorded = record(&bench, &binding).await.expect("a record");
            assert_eq!(
                (recorded.record, recorded.starts),
                (AttentionWeighingRecord::Started, 1),
                "{how:?}: one start is on record"
            );
        }
    }

    on_both_stores!(
        attention_turn_that_ended_incomplete_is_closed_and_the_next_turn_says_so,
        attention_turn_whose_input_was_never_staged_is_owed_again,
        attention_turn_never_staged_under_an_earlier_incomplete_end_goes_back_to_it,
    );

    /// THE CARRIER'S OPTIONAL MEMBER. A carrier that names an earlier
    /// incomplete end is read back with it; one that names none is the form
    /// it always was; a member of another type is refused, never dropped.
    #[test]
    fn attention_turn_carrier_keeps_what_it_says_of_an_earlier_incomplete_end() {
        let plain = a_started_turn();
        assert_eq!(
            plain.carrier(),
            serde_json::json!({
                "version": 1,
                "attempt": {
                    "realm_id": "realm",
                    "namespace": "default",
                    "binding_id": "attention_of_the_row",
                    "starts": 3,
                },
                "item_revision": 7,
            })
        );
        let after_an_incomplete_end = StartedAttentionTurn {
            earlier_incomplete_end_starts: Some(2),
            ..plain.clone()
        };
        let carrier = after_an_incomplete_end.carrier();
        assert_eq!(carrier["earlier_incomplete_end_starts"], 2);
        assert_eq!(
            StartedAttentionTurn::from_carrier(&carrier),
            Ok(after_an_incomplete_end)
        );
        assert_eq!(
            StartedAttentionTurn::from_carrier(&plain.carrier()),
            Ok(plain)
        );

        let mut of_another_type = carrier;
        of_another_type["earlier_incomplete_end_starts"] = serde_json::json!("two");
        assert!(matches!(
            StartedAttentionTurn::from_carrier(&of_another_type),
            Err(AttentionTurnCarrierRefusal::Unreadable { .. })
        ));
    }

    /// A LEDGER OF AN EARLIER VERSION. Over a copy of a store file whose
    /// ledger an earlier build wrote, before any host start has migrated it:
    /// the caller's acts answer that the ledger is of an earlier version, as
    /// a refusal of its own (not "no ledger", not "a version this binary
    /// does not know"), and write nothing.
    #[tokio::test]
    async fn attention_acts_on_a_ledger_of_an_earlier_version_answer_its_own_refusal() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("workgraph.sqlite");
        std::fs::write(
            &path,
            include_bytes!("../tests/data/attention_weighing_ledger_v1/workgraph.sqlite"),
        )
        .expect("copy the store file of the ledger's version 1");
        let store = Arc::new(SqliteWorkGraphStore::open(&path).expect("open"));
        let service = WorkGraphService::with_scope(store, "realm", WorkNamespace::default());
        let turn = a_started_turn();

        let completed = service.complete_attention_turn(&turn).await;
        assert!(
            matches!(
                completed,
                Err(AttentionTurnRefusal::EarlierLedgerVersion { version: 1 })
            ),
            "expected the earlier version's refusal for a completion, got {completed:?}"
        );
        let ended = service
            .record_attention_turn_ended(&turn, ENDED_AFTER_A_STAGE)
            .await;
        assert!(
            matches!(
                ended,
                Err(AttentionTurnRefusal::EarlierLedgerVersion { version: 1 })
            ),
            "expected the earlier version's refusal for an end, got {ended:?}"
        );
        let withdrawn = service.withdraw_attention_turn_start(&turn).await;
        assert!(
            matches!(
                withdrawn,
                Err(AttentionTurnRefusal::EarlierLedgerVersion { version: 1 })
            ),
            "expected the earlier version's refusal for a withdrawal, got {withdrawn:?}"
        );
    }

    // --- a resumed run, as the rows reach the ask ---

    type Resumed = Result<AttentionTurnResume, AttentionTurnRefusal>;

    /// The ask for a run that carries `turn` and would resume at `target`,
    /// with the switch on.
    async fn resumed<B: Bench>(bench: &B, turn: &StartedAttentionTurn, target: &str) -> Resumed {
        resumed_attention_turn(bench.store().as_ref(), turn, target, true).await
    }

    fn assert_resumed(case: &str, answer: Resumed, expected: AttentionTurnResume) {
        match answer {
            Ok(answer) => assert_eq!(answer, expected, "{case}"),
            Err(refusal) => panic!("{case}: expected {expected:?}, got the refusal {refusal:?}"),
        }
    }

    /// A turn started under its target's claim and handed over: the item,
    /// the binding and the turn the run carries.
    async fn start_a_turn_that_runs<B: Bench>(
        bench: &B,
        title: &str,
    ) -> (WorkItem, WorkAttentionBinding, StartedAttentionTurn) {
        let service = bench.service();
        let (item, binding) = goal(service, title).await;
        let item = claim(
            service,
            &item,
            target_owner(&binding),
            Some(Utc::now() + Duration::hours(1)),
        )
        .await;
        let runner = Runner::new(bench.store(), Then::Runs);
        let turn = handed_over(start(bench, &runner, &item, &binding).await);
        (item, binding, turn)
    }

    /// A RESUMED RUN GOES ON ONLY WHILE ITS TURN IS THE OUTSTANDING START.
    /// A turn is started, handed over, and its run stops. After a restart
    /// the run that carries the turn asks before it resumes: for the target
    /// the start was recorded for it goes on; for another target, with the
    /// host's switch off and while the binding is paused it is held, each
    /// with its own answer; a carrier that names a count the record is not
    /// started at is superseded. Nothing is written by any ask. After the
    /// turn's end the run is superseded.
    async fn attention_turn_of_a_resumed_run_goes_on_only_while_it_is_the_outstanding_start<
        B: Bench,
    >() {
        let bench = B::open(true).await;
        let (_, binding, turn) = start_a_turn_that_runs(&bench, "a resumed run").await;
        let started = record(&bench, &binding).await;

        let bench = bench.restart();
        assert_resumed(
            "the recorded target",
            resumed(&bench, &turn, HANDOVER_TARGET).await,
            AttentionTurnResume::Continue,
        );
        assert_resumed(
            "another target",
            resumed(&bench, &turn, "another-session").await,
            AttentionTurnResume::Held(AttentionTurnResumeHeld::AnotherTarget),
        );
        assert_resumed(
            "the switch off",
            resumed_attention_turn(bench.store().as_ref(), &turn, HANDOVER_TARGET, false).await,
            AttentionTurnResume::Held(AttentionTurnResumeHeld::Closed),
        );
        let another_count = started_turn(&binding, turn.item_revision(), turn.starts() + 1);
        assert_resumed(
            "another count",
            resumed(&bench, &another_count, HANDOVER_TARGET).await,
            AttentionTurnResume::Superseded,
        );

        let paused = pause(bench.service(), &binding).await;
        assert_resumed(
            "the binding paused",
            resumed(&bench, &turn, HANDOVER_TARGET).await,
            AttentionTurnResume::Held(AttentionTurnResumeHeld::Closed),
        );
        resume(bench.service(), &paused).await;
        assert_resumed(
            "the binding active again",
            resumed(&bench, &turn, HANDOVER_TARGET).await,
            AttentionTurnResume::Continue,
        );
        assert_eq!(record(&bench, &binding).await, started);

        complete(&bench, &turn).await.expect("the turn's end");
        assert_resumed(
            "after the end",
            resumed(&bench, &turn, HANDOVER_TARGET).await,
            AttentionTurnResume::Superseded,
        );
    }

    /// A RESUMED RUN IS HELD BESIDE A LOST CLAIM. The turn was started under
    /// its target's claim. Once the target released the item, the run that
    /// carries the turn is held, not resumed and not ended, before and
    /// after a restart, and the record stays started.
    async fn attention_turn_of_a_resumed_run_is_held_beside_a_lost_claim<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding, turn) = start_a_turn_that_runs(&bench, "a lost claim").await;
        let started = record(&bench, &binding).await;

        release(bench.service(), &item).await;
        assert_resumed(
            "released",
            resumed(&bench, &turn, HANDOVER_TARGET).await,
            AttentionTurnResume::Held(AttentionTurnResumeHeld::ClaimLost),
        );
        let bench = bench.restart();
        assert_resumed(
            "released, after a restart",
            resumed(&bench, &turn, HANDOVER_TARGET).await,
            AttentionTurnResume::Held(AttentionTurnResumeHeld::ClaimLost),
        );
        assert_eq!(record(&bench, &binding).await, started);
    }

    /// A RESUMED RUN ON A LEDGER THAT CANNOT ANSWER FOR IT. Through a store
    /// object that holds no witness the ask is refused typed. On a ledger
    /// the host's witness does not carry the machine answers "closed": the
    /// run is held. Neither resumes the run, neither ends it, and nothing is
    /// written.
    #[tokio::test]
    async fn attention_turn_of_a_resumed_run_is_held_where_the_ledger_cannot_answer() {
        let bench = Durable::open(true).await;
        let (_, binding, turn) = start_a_turn_that_runs(&bench, "no answer").await;
        let started = record(&bench, &binding).await;

        let other = Arc::new(
            SqliteWorkGraphStore::open(bench.dir.path().join("workgraph.sqlite")).expect("open"),
        );
        let asked = resumed_attention_turn(other.as_ref(), &turn, HANDOVER_TARGET, true).await;
        assert!(
            matches!(asked, Err(AttentionTurnRefusal::WitnessNotHeld)),
            "expected the ask to be refused without the witness, got {asked:?}"
        );
        drop(other);

        let Durable {
            dir,
            store,
            service,
            ..
        } = bench;
        drop(service);
        drop(store);
        let bench = Durable::over(dir, Arc::new(KeptWitness::default()));
        assert_resumed(
            "a ledger that is not carried",
            resumed(&bench, &turn, HANDOVER_TARGET).await,
            AttentionTurnResume::Held(AttentionTurnResumeHeld::Closed),
        );
        assert_eq!(record(&bench, &binding).await, started);
    }

    /// THROUGH THE SERVICE. The public ask reads the host's switch from the
    /// service. No host can say it opted in on this line, so the machine
    /// answers "closed" and the run is held; a turn of another realm is
    /// refused before the ledger is asked; a store with no ledger answers
    /// that.
    async fn attention_turn_of_a_resumed_run_is_asked_through_the_service<B: Bench>() {
        let bench = B::open(true).await;
        let (_, binding, turn) = start_a_turn_that_runs(&bench, "through the service").await;
        let started = record(&bench, &binding).await;
        assert_resumed(
            "the service's switch",
            bench
                .service()
                .resumed_attention_turn(&turn, HANDOVER_TARGET)
                .await,
            AttentionTurnResume::Held(AttentionTurnResumeHeld::Closed),
        );
        let mut elsewhere = turn.clone();
        elsewhere.attempt.realm_id = "another-realm".to_string();
        let refused = bench
            .service()
            .resumed_attention_turn(&elsewhere, HANDOVER_TARGET)
            .await;
        assert!(
            matches!(refused, Err(AttentionTurnRefusal::Store(_))),
            "expected the scope's refusal, got {refused:?}"
        );
        assert_eq!(record(&bench, &binding).await, started);

        let bare = B::open(false).await;
        let none = bare
            .service()
            .resumed_attention_turn(&turn, HANDOVER_TARGET)
            .await;
        assert!(
            matches!(none, Err(AttentionTurnRefusal::NoLedger)),
            "expected the missing ledger, got {none:?}"
        );
    }

    on_both_stores!(
        attention_turn_of_a_resumed_run_goes_on_only_while_it_is_the_outstanding_start,
        attention_turn_of_a_resumed_run_is_held_beside_a_lost_claim,
        attention_turn_of_a_resumed_run_is_asked_through_the_service,
    );

    // --- a tool call of a turn, as the rows make it ---

    /// A tool call of a turn: its metadata holds the binding's projection
    /// as the store holds it now and, with `turn`, the carrier of the start
    /// the turn was handed over under.
    async fn turn_context(
        service: &WorkGraphService,
        binding: &WorkAttentionBinding,
        turn: Option<&StartedAttentionTurn>,
    ) -> meerkat_core::ToolDispatchContext {
        let projection = service
            .attention_projection(AttentionProjectionRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the binding's projection")
            .projection;
        let overlay =
            crate::WorkGraphToolSurface::turn_overlay_for_attention_projection(&projection)
                .expect("the projection's overlay");
        let overlay = match turn {
            Some(turn) => workgraph_attention_overlay_with_started_turn(overlay, turn),
            None => overlay,
        };
        meerkat_core::ToolDispatchContext::default().with_turn_metadata(overlay.dispatch_context)
    }

    // --- a member's own write through the tools its host handed it ---

    /// The session a row's binding is bound to.
    fn target_session(binding: &WorkAttentionBinding) -> meerkat_core::SessionId {
        match &binding.target {
            crate::types::WorkAttentionTarget::Session { session_id } => session_id.clone(),
            other => panic!("the row's binding is bound to a session, got {other:?}"),
        }
    }

    /// The WorkGraph service a host that opted in to the ledger hands the
    /// member `member` for its tools: the row's service with the member's
    /// key as the origin of its writes.
    fn service_of_the_member(service: &WorkGraphService, member: WorkOwnerKey) -> WorkGraphService {
        use crate::attention_ledger_opt_in::{AttentionLedgerHost, AttentionLedgerOptIn};
        service
            .clone()
            .with_attention_ledger_host(AttentionLedgerHost::new(AttentionLedgerOptIn::OptedIn))
            .with_commit_origin(crate::WorkGraphCommitOrigin::Member(member))
    }

    /// One tool call of the member's turn, made in the session `session`:
    /// evidence is added to the turn's item under the revision `item`
    /// holds. The call carries its session, so the tools make the write
    /// through the service bound to that caller. The item as the write
    /// left it.
    async fn member_writes_its_item_in_its_session(
        members: &WorkGraphService,
        context: meerkat_core::ToolDispatchContext,
        session: &meerkat_core::SessionId,
        item: &WorkItem,
    ) -> WorkItem {
        use meerkat_core::AgentToolDispatcher as _;
        let context = context.with_runtime_identity(session.clone(), None);
        let surface = crate::WorkGraphToolSurface::new(members.clone());
        let args = serde_json::value::RawValue::from_string(
            serde_json::json!({
                "id": item.id,
                "expected_revision": item.revision,
                "evidence": { "kind": "review", "id": "the-members-own" },
            })
            .to_string(),
        )
        .expect("arguments");
        surface
            .dispatch_with_context(
                meerkat_core::ToolCallView {
                    id: "the-members-call",
                    name: "workgraph_add_evidence",
                    args: &args,
                },
                &context,
            )
            .await
            .expect("the member's write");
        let written = item_now(members, item).await;
        assert_eq!(written.revision, item.revision + 1, "one write");
        written
    }

    /// A MEMBER'S OWN WRITE THROUGH THE TOOLS ITS HOST HANDED IT OWES NO
    /// TURN. The host opted in to the ledger and handed the binding's
    /// target its tools: the service with the target's key as the origin
    /// of its writes. A turn is started and, as its work, the target
    /// writes its item with one tool call made in its session, which the
    /// tools make through the service bound to that caller. The turn's end
    /// leaves the record weighed at the revision that write left the item
    /// at, so after a restart no turn is owed for it. A write by somebody
    /// else after that owes one.
    async fn attention_turn_end_weighs_through_a_members_write_through_its_own_tools<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding, turn) = start_a_turn_that_runs(&bench, "a member's own write").await;
        let started = record(&bench, &binding).await;
        let session = target_session(&binding);
        let member = binding.target.owner_key().expect("target key");
        let members = service_of_the_member(bench.service(), member.clone());
        let bound = members
            .for_session_caller(&session)
            .await
            .expect("the service bound to the caller");
        assert_eq!(bound.caller(), Some(&member), "the caller is the member");

        let context = turn_context(bench.service(), &binding, Some(&turn)).await;
        let written =
            member_writes_its_item_in_its_session(&members, context, &session, &item).await;
        complete(&bench, &turn).await.expect("the turn's end");
        let ended = record(&bench, &binding).await.expect("the record");
        assert_eq!(
            (ended.record, ended.weighed_item_revision),
            (AttentionWeighingRecord::Weighed, written.revision),
            "weighed through the member's own write: {ended:?}, started as {started:?}"
        );

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &written, &binding).await,
            &AttentionTurnNotStarted::UpToDate,
        );
        assert_eq!(runner.count(), 0);

        let moved = move_item(bench.service(), &written).await;
        let next = handed_over(start(&bench, &runner, &moved, &binding).await);
        assert_eq!(next.starts(), 2);
    }

    /// The host's fact that one session is one member's.
    struct SessionOfAMember {
        session: meerkat_core::SessionId,
        member: WorkOwnerKey,
    }

    #[async_trait]
    impl crate::AttentionTargetRealmResolver for SessionOfAMember {
        async fn member_owner_key_for_session(
            &self,
            session_id: &meerkat_core::SessionId,
        ) -> Result<Option<WorkOwnerKey>, crate::WorkGraphError> {
            Ok((session_id == &self.session).then(|| self.member.clone()))
        }
    }

    /// THE SAME FOR A MOB MEMBER WHOSE BINDING NAMES ITS SESSION. The
    /// binding's target is a session, and the host says that session is a
    /// mob member's. The member's tools write under the member's key, and
    /// a call made in that session is bound to the member. Its write
    /// during its turn is its own: the turn's end leaves the record
    /// weighed at the revision the write left the item at, and no turn is
    /// owed for it.
    async fn attention_turn_end_weighs_through_the_write_of_a_member_bound_by_its_session<
        B: Bench,
    >() {
        let bench = B::open(true).await;
        let (item, binding, turn) =
            start_a_turn_that_runs(&bench, "a member bound by its session").await;
        let started = record(&bench, &binding).await;
        let session = target_session(&binding);
        let member =
            WorkOwnerKey::mob_agent("mob-of-the-row", "member-of-the-row").expect("a member's key");
        let members = service_of_the_member(bench.service(), member.clone())
            .with_attention_realm_resolver(Arc::new(SessionOfAMember {
                session: session.clone(),
                member: member.clone(),
            }));
        let bound = members
            .for_session_caller(&session)
            .await
            .expect("the service bound to the caller");
        assert_eq!(bound.caller(), Some(&member), "the caller is the member");

        let context = turn_context(bench.service(), &binding, Some(&turn)).await;
        let written =
            member_writes_its_item_in_its_session(&members, context, &session, &item).await;
        complete(&bench, &turn).await.expect("the turn's end");
        let ended = record(&bench, &binding).await.expect("the record");
        assert_eq!(
            (ended.record, ended.weighed_item_revision),
            (AttentionWeighingRecord::Weighed, written.revision),
            "weighed through the member's own write: {ended:?}, started as {started:?}"
        );

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &written, &binding).await,
            &AttentionTurnNotStarted::UpToDate,
        );
        assert_eq!(runner.count(), 0);
    }

    /// THE SESSION A MEMBER'S CALL IS MADE IN IS THAT MEMBER'S, WITH NO
    /// RESOLVER. The binding names a session and the host has no resolver,
    /// so the call is bound to the session itself. The member's tools write
    /// under the member's key in a call made in that session: the write is
    /// the member's own by the session of its call alone. The turn's end
    /// leaves the record weighed at the written revision, and no turn is
    /// owed for it.
    async fn attention_turn_end_weighs_through_a_members_write_in_the_session_of_its_call<
        B: Bench,
    >() {
        let bench = B::open(true).await;
        let (item, binding, turn) =
            start_a_turn_that_runs(&bench, "a member in the session of its call").await;
        let session = target_session(&binding);
        let member =
            WorkOwnerKey::mob_agent("mob-of-the-row", "member-of-the-row").expect("a member's key");
        let members = service_of_the_member(bench.service(), member.clone());
        assert!(
            members.attention_realm_resolver().is_none(),
            "the row's host has no resolver"
        );
        let bound = members
            .for_session_caller(&session)
            .await
            .expect("the service bound to the caller");
        assert_eq!(
            bound.caller(),
            Some(&binding.target.owner_key().expect("the session's key")),
            "the caller is the session itself"
        );
        assert_ne!(bound.caller(), Some(&member));

        let context = turn_context(bench.service(), &binding, Some(&turn)).await;
        let written =
            member_writes_its_item_in_its_session(&members, context, &session, &item).await;
        complete(&bench, &turn).await.expect("the turn's end");
        let ended = record(&bench, &binding).await.expect("the record");
        assert_eq!(
            (ended.record, ended.weighed_item_revision),
            (AttentionWeighingRecord::Weighed, written.revision),
            "weighed through the member's own write: {ended:?}"
        );

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &written, &binding).await,
            &AttentionTurnNotStarted::UpToDate,
        );
        assert_eq!(runner.count(), 0);
    }

    /// The host's facts that each of some sessions is one member's.
    struct SessionsOfMembers(Vec<(meerkat_core::SessionId, WorkOwnerKey)>);

    #[async_trait]
    impl crate::AttentionTargetRealmResolver for SessionsOfMembers {
        async fn member_owner_key_for_session(
            &self,
            session_id: &meerkat_core::SessionId,
        ) -> Result<Option<WorkOwnerKey>, crate::WorkGraphError> {
            Ok(self
                .0
                .iter()
                .find(|(session, _)| session == session_id)
                .map(|(_, member)| member.clone()))
        }
    }

    /// ANOTHER MEMBER'S WRITE FROM ITS OWN SESSION OWES THE PURSUER ONE
    /// TURN. The pursuer's binding names the pursuer's session, and the
    /// host knows both members' sessions. While the pursuer's turn runs,
    /// another member writes the item with a tool call made in its own
    /// session, under its own key: the call is bound to that member and
    /// the write is another's for the pursuer's binding. The turn's end
    /// leaves the record weighed where the turn started with that write
    /// marked, and after a restart exactly one more turn is handed over.
    async fn attention_write_of_another_member_in_its_own_session_owes_the_pursuer_one_turn<
        B: Bench,
    >() {
        let bench = B::open(true).await;
        let (item, binding, turn) =
            start_a_turn_that_runs(&bench, "another member writes from its own session").await;
        let pursuers_session = target_session(&binding);
        let pursuer =
            WorkOwnerKey::mob_agent("mob-of-the-row", "the-pursuer").expect("a member's key");
        let other =
            WorkOwnerKey::mob_agent("mob-of-the-row", "another-member").expect("a member's key");
        let others_session = meerkat_core::SessionId::new();
        let others = service_of_the_member(bench.service(), other.clone())
            .with_attention_realm_resolver(Arc::new(SessionsOfMembers(vec![
                (pursuers_session, pursuer),
                (others_session.clone(), other.clone()),
            ])));
        let bound = others
            .for_session_caller(&others_session)
            .await
            .expect("the service bound to the caller");
        assert_eq!(
            bound.caller(),
            Some(&other),
            "the caller is the other member"
        );

        // The other member is under no binding: its call carries no
        // projection, only the session it is made in.
        let written = member_writes_its_item_in_its_session(
            &others,
            meerkat_core::ToolDispatchContext::default(),
            &others_session,
            &item,
        )
        .await;
        complete(&bench, &turn).await.expect("the turn's end");
        let ended = record(&bench, &binding).await.expect("the record");
        assert_eq!(
            (
                ended.record,
                ended.weighed_item_revision,
                ended.marked_item_revision
            ),
            (
                AttentionWeighingRecord::Weighed,
                item.revision,
                written.revision
            ),
            "weighed where the turn started, the other member's write marked: {ended:?}"
        );

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        let next = handed_over(start(&bench, &runner, &written, &binding).await);
        assert_eq!(
            next.starts(),
            2,
            "one more turn for the other member's write"
        );
        assert_eq!(runner.count(), 1, "exactly one");
    }

    /// A CALL IN A SESSION THE HOST GIVES A MEMBER IS THAT MEMBER'S,
    /// WHOEVER'S TOOLS MAKE IT. The binding names a session, and the host
    /// says that session is one member's. Tools the host handed another
    /// member are called in it and write the item: the call is bound to the
    /// session's member, the writer of the mark is that bound caller and
    /// not the origin of the tools, and the write is its own for the
    /// binding. The turn's end leaves the record weighed at the revision
    /// the write left the item at, and no turn is owed for it.
    async fn attention_write_in_a_session_the_host_gives_a_member_is_that_members<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding, turn) =
            start_a_turn_that_runs(&bench, "another member's tools in the session").await;
        let session = target_session(&binding);
        let of_the_session = WorkOwnerKey::mob_agent("mob-of-the-row", "member-of-the-session")
            .expect("a member's key");
        let handed_the_tools =
            WorkOwnerKey::mob_agent("mob-of-the-row", "another-member").expect("a member's key");
        let tools = service_of_the_member(bench.service(), handed_the_tools)
            .with_attention_realm_resolver(Arc::new(SessionOfAMember {
                session: session.clone(),
                member: of_the_session.clone(),
            }));
        let bound = tools
            .for_session_caller(&session)
            .await
            .expect("the service bound to the caller");
        assert_eq!(
            bound.caller(),
            Some(&of_the_session),
            "the call's session is the session's member's"
        );

        let context = turn_context(bench.service(), &binding, Some(&turn)).await;
        let written = member_writes_its_item_in_its_session(&tools, context, &session, &item).await;
        complete(&bench, &turn).await.expect("the turn's end");
        let ended = record(&bench, &binding).await.expect("the record");
        assert_eq!(
            (
                ended.record,
                ended.weighed_item_revision,
                ended.marked_item_revision
            ),
            (AttentionWeighingRecord::Weighed, written.revision, 0),
            "weighed through the write of the call's own member, nothing marked: {ended:?}"
        );

        let bench = bench.restart();
        let runner = Runner::new(bench.store(), Then::Runs);
        assert_not_started(
            start(&bench, &runner, &written, &binding).await,
            &AttentionTurnNotStarted::UpToDate,
        );
        assert_eq!(runner.count(), 0);
    }

    /// The record of `binding`, which must stand moved to `written` with no
    /// mark: what a write the store took as the writer's own leaves.
    async fn assert_moved_as_its_own<B: Bench>(
        bench: &B,
        binding: &WorkAttentionBinding,
        written: &WorkItem,
        site: &str,
    ) {
        let now = record(bench, binding).await.expect("the record");
        assert_eq!(
            (
                now.record,
                now.weighed_item_revision,
                now.marked_item_revision
            ),
            (AttentionWeighingRecord::Baselined, written.revision, 0),
            "{site}: the member's own write moves its record and marks nothing: {now:?}"
        );
    }

    /// EVERY ITEM WRITE OF THE SERVICE NAMES THE WRITER'S SESSIONS, FOR THE
    /// ITEM IT WRITES. The binding names a session the host's resolver says
    /// is a mob member's, and the member writes the item through its
    /// service with no call dispatched in any session: the resolver's
    /// answer alone ties the binding to the writer. A readiness
    /// observation, a claim and a plain write each move the member's
    /// record to the revision they made and mark nothing. The close is
    /// made and moves no record: it stops the item's bindings with it.
    async fn attention_item_writes_of_a_member_the_resolver_ties_to_its_binding_are_its_own<
        B: Bench,
    >() {
        let bench = B::open(true).await;
        let member =
            WorkOwnerKey::mob_agent("mob-of-the-row", "member-of-the-row").expect("a member's key");
        // The member's service on a host that says `binding`'s session is
        // the member's.
        let service_where_the_session_is_the_members = |binding: &WorkAttentionBinding| {
            service_of_the_member(bench.service(), member.clone()).with_attention_realm_resolver(
                Arc::new(SessionOfAMember {
                    session: target_session(binding),
                    member: member.clone(),
                }),
            )
        };

        // An item that waits for its time: the readiness observation.
        let gate = Utc::now() + Duration::hours(1);
        let (waiting, binding) =
            goal_waiting_until(bench.service(), "a member's observation", Some(gate)).await;
        let observed = service_where_the_session_is_the_members(&binding)
            .observe_readiness(crate::types::ObserveReadinessRequest {
                id: waiting.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: waiting.revision,
                observed_at: gate,
            })
            .await
            .expect("the readiness observation");
        assert!(
            observed.revision > waiting.revision,
            "the observation writes"
        );
        assert_moved_as_its_own(&bench, &binding, &observed, "the readiness observation").await;

        // An item that waits for nothing: the claim, a plain write, the close.
        let (item, binding) = goal(bench.service(), "each item write of a member").await;
        let members = service_where_the_session_is_the_members(&binding);
        let claimed = claim(&members, &item, target_owner(&binding), None).await;
        assert!(claimed.revision > item.revision, "the claim writes");
        assert_moved_as_its_own(&bench, &binding, &claimed, "the claim").await;

        let moved = move_item(&members, &claimed).await;
        assert_moved_as_its_own(&bench, &binding, &moved, "the item write").await;

        // The close stops the item's bindings in the same write, so it
        // leaves the record where the last write put it, whoever closes.
        let closed = members
            .close(crate::CloseWorkItemRequest {
                id: moved.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: moved.revision,
                status: crate::WorkStatus::Completed,
            })
            .await
            .expect("the close");
        assert!(closed.revision > moved.revision, "the close writes");
        assert_moved_as_its_own(&bench, &binding, &moved, "after the close").await;
    }

    /// THE SESSION OF A CALL IS THE ONLY SESSION TAKEN AS THE CALLER'S FOR
    /// THAT CALL. The member's call is dispatched in a session the host
    /// knows nobody for, which is not the session its binding names: the
    /// call is bound to the session it was made in. The host's resolver
    /// ties the binding's session to the member whose tools make the call,
    /// and for this call nobody asks it: the binding is another's for the
    /// write, the record is marked and a turn is owed. One more turn is
    /// owed, never one excused.
    async fn attention_write_in_another_session_than_its_bindings_owes_a_turn<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a call made in another session").await;
        let session = target_session(&binding);
        let member =
            WorkOwnerKey::mob_agent("mob-of-the-row", "member-of-the-row").expect("a member's key");
        let members = service_of_the_member(bench.service(), member.clone())
            .with_attention_realm_resolver(Arc::new(SessionOfAMember { session, member }));
        let elsewhere = meerkat_core::SessionId::new();
        let bound = members
            .for_session_caller(&elsewhere)
            .await
            .expect("the service bound to the caller");
        assert_eq!(
            bound.caller(),
            Some(&WorkOwnerKey::session(elsewhere.to_string()).expect("the session's key")),
            "the host knows nobody for the session of the call"
        );
        let before = record(&bench, &binding).await.expect("the record");
        assert_eq!(
            before.record,
            AttentionWeighingRecord::Baselined,
            "made by its own target, the binding begins baselined: {before:?}"
        );

        let written = move_item(&bound, &item).await;
        assert!(written.revision > item.revision, "the write is made");
        let now = record(&bench, &binding).await.expect("the record");
        assert_eq!(
            now.record,
            AttentionWeighingRecord::NeverWeighed,
            "a call in another session: the write is another's for the binding and a turn \
             is owed: {now:?}"
        );
    }

    /// The host's resolver, failing.
    struct FailingResolver;

    #[async_trait]
    impl crate::AttentionTargetRealmResolver for FailingResolver {
        async fn member_owner_key_for_session(
            &self,
            _session_id: &meerkat_core::SessionId,
        ) -> Result<Option<WorkOwnerKey>, crate::WorkGraphError> {
            Err(crate::WorkGraphError::Store(
                "the row's resolver does not answer".to_string(),
            ))
        }
    }

    /// A RESOLVER THAT FAILS WHERE THE MARK IS BUILT REFUSES NO WRITE. A
    /// member's item write asks the host whose the binding's session is,
    /// and the host's resolver fails. The write is made all the same: the
    /// session the host could not answer for is left out, so the binding
    /// is another's for the write, its record is marked and a turn is
    /// owed. One more turn is owed, never one excused.
    async fn attention_item_write_is_made_when_the_resolver_fails_at_its_mark<B: Bench>() {
        let bench = B::open(true).await;
        let (item, binding) = goal(bench.service(), "a resolver that fails").await;
        let before = record(&bench, &binding).await.expect("the record");
        assert_eq!(
            before.record,
            AttentionWeighingRecord::Baselined,
            "made by its own target, the binding begins baselined: {before:?}"
        );
        let member =
            WorkOwnerKey::mob_agent("mob-of-the-row", "member-of-the-row").expect("a member's key");
        let members = service_of_the_member(bench.service(), member)
            .with_attention_realm_resolver(Arc::new(FailingResolver));

        let written = move_item(&members, &item).await;
        assert!(written.revision > item.revision, "the write is made");
        let now = record(&bench, &binding).await.expect("the record");
        assert_eq!(
            now.record,
            AttentionWeighingRecord::NeverWeighed,
            "the session the host could not answer for is nobody's own: the write is \
             another's for the binding and a turn is owed: {now:?}"
        );
    }

    on_both_stores!(
        attention_turn_end_weighs_through_a_members_write_through_its_own_tools,
        attention_turn_end_weighs_through_the_write_of_a_member_bound_by_its_session,
        attention_turn_end_weighs_through_a_members_write_in_the_session_of_its_call,
        attention_write_of_another_member_in_its_own_session_owes_the_pursuer_one_turn,
        attention_write_in_a_session_the_host_gives_a_member_is_that_members,
        attention_item_writes_of_a_member_the_resolver_ties_to_its_binding_are_its_own,
        attention_write_in_another_session_than_its_bindings_owes_a_turn,
        attention_item_write_is_made_when_the_resolver_fails_at_its_mark,
    );
}
