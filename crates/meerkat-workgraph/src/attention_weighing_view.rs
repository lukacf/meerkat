//! What an authorized reader is shown of the attention weighing ledger.
//!
//! The ledger (`store::attention_weighing`) remembers, per attention binding,
//! whether a turn is owed and what was started. These are the wire types of
//! its read: one answer per binding, with every "nothing here" case as a
//! typed answer of its own. A reader never has to tell a store without a
//! ledger from a binding without a row from a row nobody can read by the
//! absence of a member.
//!
//! Nothing here decides anything. The record value, the counts and the
//! revisions are the row's own, and the verdict is the one
//! `WorkAttentionLifecycleMachine` gave for the row in the store's reading.
//! `evidence` is that verdict read for one question (does the ledger's
//! evidence carry the row), by an exhaustive match and by nothing else.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::attention_start_pass::AttentionStartPass;
use crate::machines::work_attention_lifecycle as attention_dsl;
use crate::targets::WorkItemView;
use crate::types::{WorkAttentionBinding, WorkAttentionBindingId, WorkItemId, WorkOwnerKey};

/// The open form of a growing vocabulary's schema: the words this version
/// knows, and any other string. A reader generated from the schema keeps a
/// word a later version adds, instead of refusing the answer that carries
/// it. It changes what the schema says and nothing in what Rust reads or
/// writes: the enum stays the list of words this version knows.
#[cfg(feature = "schema")]
pub(crate) fn open_vocabulary_schema(schema: &mut schemars::Schema) {
    let any_string = serde_json::json!({
        "description": "A word this version does not know, as it was sent.",
        "type": "string"
    });
    let object = schema.ensure_object();
    if let Some(serde_json::Value::Array(mut words)) = object.remove("oneOf") {
        words.push(any_string);
        object.insert("anyOf".to_owned(), serde_json::Value::Array(words));
    } else if let Some(words) = object.remove("enum") {
        object.remove("type");
        object.insert(
            "anyOf".to_owned(),
            serde_json::json!([{ "type": "string", "enum": words }, any_string]),
        );
    }
}

/// The value of a binding's weighing record, as the ledger row holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transform = open_vocabulary_schema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionWeighingRecordValue {
    /// The row holds the machine's "no record" value. No arm of the machine
    /// writes it into a row; it is shown as itself if a row ever holds it.
    NoRecord,
    /// The record was marked unweighed: a turn is owed whatever the item's
    /// revision is.
    NeverWeighed,
    /// The record began with its binding, at the item's revision of that
    /// moment. No turn was started for it yet.
    Baselined,
    /// A started turn completed: the record is weighed at `item_revision`.
    Weighed,
    /// A turn start is committed and its completion is not recorded. It says
    /// attempted: whether the turn ran is not recorded.
    Started,
    /// The binding was created beside a start of its item that nobody could
    /// account for. Nothing is owed and nothing starts.
    Unresolved,
    /// A started turn's run ended without completing after a model request
    /// was staged: what the run did is not known. The started revision
    /// (`item_revision`), the count and the claim of that start are kept.
    /// The old request is never sent again, and nothing starts until a
    /// write by a named writer other than the binding's own target is
    /// marked past the started revision or an operator reconciles the
    /// record.
    EndedIncomplete,
}

impl From<attention_dsl::AttentionWeighingRecord> for AttentionWeighingRecordValue {
    fn from(record: attention_dsl::AttentionWeighingRecord) -> Self {
        match record {
            attention_dsl::AttentionWeighingRecord::NoRecord => Self::NoRecord,
            attention_dsl::AttentionWeighingRecord::NeverWeighed => Self::NeverWeighed,
            attention_dsl::AttentionWeighingRecord::Baselined => Self::Baselined,
            attention_dsl::AttentionWeighingRecord::Weighed => Self::Weighed,
            attention_dsl::AttentionWeighingRecord::Started => Self::Started,
            attention_dsl::AttentionWeighingRecord::Unresolved => Self::Unresolved,
            attention_dsl::AttentionWeighingRecord::EndedIncomplete => Self::EndedIncomplete,
        }
    }
}

/// The machine's verdict over the row, the item's revision and the item's
/// claim, in the store's reading at the store's clock. It is what a turn
/// start offered at that moment would have met; it starts nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transform = open_vocabulary_schema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionWeighingVerdictValue {
    /// The binding has no record: it is never called owed.
    NoRecord,
    /// A turn is owed for the item's revision.
    Owed,
    /// The record is weighed at the item's revision: no turn is owed.
    UpToDate,
    /// The binding is not Active. The machine judges nothing else of it.
    NotActive,
    /// A start is outstanding: no second turn starts before its completion.
    Started,
    /// The record is bound to a claim its target no longer holds, or
    /// another owner holds the item.
    ClaimLost,
    /// The target holds a live claim the record is not bound to yet.
    ClaimChanged,
    /// The ledger's evidence does not carry the row: it is of another epoch
    /// than the ledger's, names another item or target than its binding's,
    /// or stands ahead of its item.
    Untrusted,
    /// The record is unresolved: an earlier start was left behind.
    Unresolved,
    /// The host has not opted in to starting attention turns: nothing
    /// starts, whatever the record says. A row's `verdict` is asked with
    /// the switch on and never gives it.
    OptedOut,
    /// The host's continuity witness does not carry the ledger: nothing
    /// starts until a declared restore. A row's `verdict` is asked as if
    /// the witness carried the ledger and never gives it.
    ContinuityNotCarried,
    /// The record's start ended incomplete and no write by another than a
    /// pursuer is marked past the started revision: nothing is owed and
    /// nothing starts, whether or not the item has moved since. The
    /// machine cannot tell another's write from the ended run's own, so a
    /// moved item with no marked writer waits here. With such a mark the
    /// verdict is `owed`, for one turn under the next count.
    EndedIncomplete,
}

impl From<attention_dsl::AttentionWeighingVerdict> for AttentionWeighingVerdictValue {
    fn from(verdict: attention_dsl::AttentionWeighingVerdict) -> Self {
        match verdict {
            attention_dsl::AttentionWeighingVerdict::NoRecord => Self::NoRecord,
            attention_dsl::AttentionWeighingVerdict::Owed => Self::Owed,
            attention_dsl::AttentionWeighingVerdict::UpToDate => Self::UpToDate,
            attention_dsl::AttentionWeighingVerdict::NotActive => Self::NotActive,
            attention_dsl::AttentionWeighingVerdict::Started => Self::Started,
            attention_dsl::AttentionWeighingVerdict::ClaimLost => Self::ClaimLost,
            attention_dsl::AttentionWeighingVerdict::ClaimChanged => Self::ClaimChanged,
            attention_dsl::AttentionWeighingVerdict::Untrusted => Self::Untrusted,
            attention_dsl::AttentionWeighingVerdict::Unresolved => Self::Unresolved,
            attention_dsl::AttentionWeighingVerdict::OptedOut => Self::OptedOut,
            attention_dsl::AttentionWeighingVerdict::ContinuityNotCarried => {
                Self::ContinuityNotCarried
            }
            attention_dsl::AttentionWeighingVerdict::EndedIncomplete => Self::EndedIncomplete,
        }
    }
}

/// Whether the ledger's evidence carries the row, as the machine judged it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transform = open_vocabulary_schema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionLedgerEvidence {
    /// The machine trusted the row: it went on to judge the record.
    Carried,
    /// The machine answered Untrusted: the row is weighed by nothing,
    /// whatever it says.
    NotCarried,
    /// The machine answered before it looked at the evidence: the binding is
    /// not Active, or the row holds no record. Trust is not known from this
    /// reading, in either direction.
    NotJudged,
}

impl AttentionLedgerEvidence {
    /// The machine's verdict, read for the one question. The machine asks in
    /// a fixed order (not Active, no record, not trusted, then the record),
    /// so every verdict after "untrusted" was given for a trusted row.
    fn of(verdict: attention_dsl::AttentionWeighingVerdict) -> Self {
        match verdict {
            attention_dsl::AttentionWeighingVerdict::Untrusted => Self::NotCarried,
            attention_dsl::AttentionWeighingVerdict::NotActive
            | attention_dsl::AttentionWeighingVerdict::OptedOut
            | attention_dsl::AttentionWeighingVerdict::ContinuityNotCarried
            | attention_dsl::AttentionWeighingVerdict::NoRecord => Self::NotJudged,
            attention_dsl::AttentionWeighingVerdict::Owed
            | attention_dsl::AttentionWeighingVerdict::UpToDate
            | attention_dsl::AttentionWeighingVerdict::Started
            | attention_dsl::AttentionWeighingVerdict::ClaimLost
            | attention_dsl::AttentionWeighingVerdict::ClaimChanged
            | attention_dsl::AttentionWeighingVerdict::Unresolved
            | attention_dsl::AttentionWeighingVerdict::EndedIncomplete => Self::Carried,
        }
    }
}

/// The receipt of one reconciliation of a binding's record: the attributed
/// act that took the record out of an attempt nobody could account for and
/// left it baselined, or that acknowledged an incomplete end. It is the
/// ledger's own receipt for this binding. A receipt says who acted and on
/// what; it never says what an ended run did, or that its effects are
/// known or safe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AttentionReconciliationView {
    /// The item revision the actor read and fenced the act by. An act that
    /// baselined the record left it at this revision. An acknowledgment
    /// that kept a named mark (`kept_marked_item_revision` is not `0`)
    /// left the record at the revision it stood at: this is then the
    /// fence only.
    pub item_revision: u64,
    /// The count of the attempt that was reconciled.
    pub starts: u64,
    /// The record's value before the act. `started`, `unresolved` or
    /// `ended_incomplete`: the act took the record out of that attempt
    /// (baselined at `item_revision`, unless it was an acknowledgment that
    /// kept a named mark). Any other value: the act only acknowledged an
    /// incomplete end on a record that had moved on, and left that value
    /// as it was.
    pub reconciled_from: AttentionWeighingRecordValue,
    /// The count of the start whose incomplete end this act acknowledged;
    /// `0` when it acknowledged none. Acknowledged means seen by the
    /// principal, never resolved: the effects of that run stay unknown.
    pub acknowledged_incomplete_end_starts: u64,
    /// The revision of the write by a named writer that was marked when
    /// this act acknowledged an incomplete end, and that the act kept
    /// owed; `0` when it kept none (every ordinary reconciliation, and
    /// every acknowledgment taken with no mark). It is the machine's own
    /// word for the act: it reads the same after the owed turn started
    /// and the row's mark is spent.
    pub kept_marked_item_revision: u64,
    /// Who reconciled, as the act gave it.
    pub principal: String,
    /// Why, as the act gave it.
    pub reason: String,
    /// When the act was made: the store's clock reading for it, as the
    /// receipt keeps it (UTC).
    pub at: DateTime<Utc>,
}

impl AttentionReconciliationView {
    /// The view of one of the ledger's receipts.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        item_revision: u64,
        starts: u64,
        reconciled_from: attention_dsl::AttentionWeighingRecord,
        acknowledged_incomplete_end_starts: u64,
        kept_marked_item_revision: u64,
        principal: String,
        reason: String,
        at: DateTime<Utc>,
    ) -> Self {
        Self {
            item_revision,
            starts,
            reconciled_from: reconciled_from.into(),
            acknowledged_incomplete_end_starts,
            kept_marked_item_revision,
            principal,
            reason,
            at,
        }
    }
}

/// The machine's answer to the host's switch for one binding. Starting
/// attention turns is opt-in: a host says so in its configuration, and the
/// lifecycle machine is handed that statement as it is. This is what the
/// machine made of it for the binding, whether or not the store has a
/// ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transform = open_vocabulary_schema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionTurnStarts {
    /// The machine answered OptedOut: the host has not opted in. No
    /// attention turn starts for this binding, whatever its record says.
    OptedOut,
    /// The host has opted in: the machine went past the switch and judged
    /// the binding's record. What it found is the ledger's answer.
    OptedIn,
    /// The binding is not Active: the machine answered that before it
    /// looked at the host's switch.
    NotActive,
    /// The store behind this service gave no answer (it does not offer the
    /// read, or the read failed). Nothing is known of the switch from this
    /// answer.
    Unanswered,
}

impl AttentionTurnStarts {
    /// The machine's verdict under the host's switch, read for the one
    /// question. The machine asks in a fixed order: a binding that is not
    /// Active, then the host's switch, then the witness's continuity, then
    /// the record. So OptedOut is the switch, NotActive was answered before
    /// it, and every other verdict was given past it.
    pub(crate) fn of(verdict: attention_dsl::AttentionWeighingVerdict) -> Self {
        match verdict {
            attention_dsl::AttentionWeighingVerdict::OptedOut => Self::OptedOut,
            attention_dsl::AttentionWeighingVerdict::NotActive => Self::NotActive,
            attention_dsl::AttentionWeighingVerdict::ContinuityNotCarried
            | attention_dsl::AttentionWeighingVerdict::NoRecord
            | attention_dsl::AttentionWeighingVerdict::Owed
            | attention_dsl::AttentionWeighingVerdict::UpToDate
            | attention_dsl::AttentionWeighingVerdict::Started
            | attention_dsl::AttentionWeighingVerdict::ClaimLost
            | attention_dsl::AttentionWeighingVerdict::ClaimChanged
            | attention_dsl::AttentionWeighingVerdict::Untrusted
            | attention_dsl::AttentionWeighingVerdict::Unresolved
            | attention_dsl::AttentionWeighingVerdict::EndedIncomplete => Self::OptedIn,
        }
    }
}

/// What the host's continuity witness holds for the ledger, as the store
/// handle behind this service read it. The tag `witness` says which answer
/// it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "witness", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionWitnessView {
    /// This store handle holds no witness. For the machine it names
    /// nothing, so nothing starts through this handle.
    NotHeld,
    /// What the witness's reading that settles nothing gives: its values
    /// as they are stored, or, while it names nothing, zero counts that
    /// are not its stored counts (where it was told of a resolution it
    /// has not counted, the epoch is still its own). A read settles
    /// none of the witness's pending intents.
    Held {
        /// Whether the witness names this ledger. False when it is absent,
        /// unreadable, of an unknown version, another ledger's, or
        /// unseated, and for the moment in which it was told of a
        /// resolution it has not counted (the verdict then says
        /// `announcement_outstanding`).
        names_ledger: bool,
        /// The ledger epoch the witness is seated at.
        epoch: u64,
        /// The witness's count of committed turn starts.
        starts: u64,
        /// The witness's count of committed resolutions (completions,
        /// withdrawals and reconciliations).
        resolutions: u64,
    },
}

/// Whether the host's witness carries the ledger: the machine's answer for
/// the ledger's values and the witness's, or the witness's own word that
/// this moment is not settled yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transform = open_vocabulary_schema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionContinuityVerdict {
    /// The witness names the ledger at the ledger's epoch and with the
    /// ledger's two counts.
    Carried,
    /// It does not: no attention turn starts and none is resolved in this
    /// store until a declared restore.
    NotCarried,
    /// The witness carries the ledger, and the store was written past the
    /// ledger by a writer that knows no ledger (an earlier build, or a
    /// store object that holds no witness): no attention turn starts and
    /// none is resolved in this store until a declared restore.
    StoreWrittenPast,
    /// Not settled yet, ask again: the witness was told of a resolution it
    /// has not counted, so for this moment it names nothing. It is the
    /// witness's own word, never read from the counts, and it is not "not
    /// carried": the next act in the store counts the resolution or finds
    /// the mismatch, and nothing is closed by this answer.
    AnnouncementOutstanding,
}

impl AttentionContinuityVerdict {
    /// The witness's own word for this moment, as the ledger's read takes
    /// it (only at the ledger's epoch), and the machine's answer to the
    /// continuity observation. While the witness says a resolution it
    /// was told of is not counted yet, it names nothing and the machine
    /// answers "not carried" for that: the witness's word is shown in its
    /// place.
    pub(crate) fn of(
        not_settled_yet: bool,
        carried: bool,
        cause: attention_dsl::AttentionContinuityCause,
    ) -> Self {
        match (not_settled_yet, carried) {
            (true, true | false) => Self::AnnouncementOutstanding,
            (false, true) => Self::Carried,
            // The machine's cause for a ledger that is not carried, by name.
            (false, false) => match cause {
                attention_dsl::AttentionContinuityCause::StoreWrittenPast => Self::StoreWrittenPast,
                attention_dsl::AttentionContinuityCause::NotCarriedByTheWitness
                | attention_dsl::AttentionContinuityCause::Carried => Self::NotCarried,
            },
        }
    }
}

/// Whether a start can be made in this store at all: the ledger's own
/// counts, the witness's, and the machine's verdict over the two. The host
/// keeps the witness outside the state the ledger lives in, so that a copy
/// of that state put back is told from an ordinary restart. The tag
/// `continuity` says which answer it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "continuity", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionContinuityView {
    /// No ledger head was read: the store has no ledger, or one this binary
    /// cannot read. `attention_weighing` says which.
    NoHead,
    /// The ledger's head and the witness, as read.
    Read {
        /// The ledger's epoch. A declared restore raises it.
        ledger_epoch: u64,
        /// The ledger's store-wide count of committed turn starts.
        ledger_starts: u64,
        /// The ledger's store-wide count of committed resolutions.
        ledger_resolutions: u64,
        /// Whether a witness was enrolled for the ledger, by its creation
        /// or by a declared restore.
        enrolled: bool,
        /// What the witness holds.
        witness: AttentionWitnessView,
        /// The machine's verdict over the ledger's values and the
        /// witness's, or the witness's own word that this moment is not
        /// settled yet.
        verdict: AttentionContinuityVerdict,
    },
    /// The store behind this service gave no answer. Nothing is known of
    /// the ledger's continuity from this answer.
    Unanswered,
}

impl AttentionContinuityView {
    /// The view of one reading of the ledger's head and the witness, with
    /// the verdict for that moment ([`AttentionContinuityVerdict::of`]: the
    /// witness's own word, or the machine's answer).
    pub(crate) fn read(
        ledger_epoch: u64,
        ledger_starts: u64,
        ledger_resolutions: u64,
        enrolled: bool,
        witness: AttentionWitnessView,
        verdict: AttentionContinuityVerdict,
    ) -> Self {
        Self::Read {
            ledger_epoch,
            ledger_starts,
            ledger_resolutions,
            enrolled,
            witness,
            verdict,
        }
    }
}

/// One reading of a binding's attention weighing, as a store gives it: the
/// machine's answer to the host's switch, what the ledger holds, and whether
/// the host's witness carries the ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttentionWeighingReading {
    pub turn_starts: AttentionTurnStarts,
    pub ledger: AttentionWeighingView,
    pub continuity: AttentionContinuityView,
}

impl AttentionWeighingReading {
    /// One reading, member by member. The struct may gain members: a store
    /// outside this crate builds its answer here, never by a literal.
    pub fn new(
        turn_starts: AttentionTurnStarts,
        ledger: AttentionWeighingView,
        continuity: AttentionContinuityView,
    ) -> Self {
        Self {
            turn_starts,
            ledger,
            continuity,
        }
    }

    /// The reading of a store that gave none.
    pub fn unanswered() -> Self {
        Self {
            turn_starts: AttentionTurnStarts::Unanswered,
            ledger: AttentionWeighingView::Unanswered,
            continuity: AttentionContinuityView::Unanswered,
        }
    }
}

/// The goal status with what the attention weighing ledger holds for the
/// goal's binding: the answer of `workgraph/goal/status`.
///
/// On the wire it is the goal status object (`item`, with the item's
/// targets where one is set, and `attention`) and four more members, under
/// the schema name `GoalStatusResult`. A service that knows the read always
/// answers the four, each as a typed answer of its own where there is
/// nothing to show; one is absent only in an answer from a service that
/// does not know the read.
///
/// In Rust it is what `WorkGraphService::goal_attention_status` answers. The
/// struct `GoalStatusResult`, which `WorkGraphService::goal_status` answers,
/// keeps its two members.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "GoalStatusResult"))]
#[non_exhaustive]
pub struct GoalAttentionStatus {
    /// The goal's item, with its targets.
    #[cfg_attr(feature = "schema", schemars(with = "crate::types::WorkItem"))]
    pub item: WorkItemView,
    /// The goal's attention binding.
    pub attention: WorkAttentionBinding,
    /// What the attention weighing ledger holds for this binding: its
    /// record, the turn starts committed for it, and whether the ledger's
    /// evidence carries it. Every "nothing here" case is an answer of its
    /// own (`no_ledger`, `no_row`, `unreadable_row`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_weighing: Option<AttentionWeighingView>,
    /// The lifecycle machine's answer to the host's switch for this
    /// binding: `opted_out` while the host has not opted in to starting
    /// attention turns, whatever the ledger holds and whether or not the
    /// store has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_turn_starts: Option<AttentionTurnStarts>,
    /// Whether the host's continuity witness carries the store's ledger:
    /// the ledger's epoch and its counts of committed starts and
    /// resolutions, the witness's, and the lifecycle machine's verdict over
    /// them, or the witness's own word that a resolution it was told of is
    /// not counted yet (`announcement_outstanding`: not settled, read
    /// again). While it is `not_carried` no attention turn starts in the
    /// store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_continuity: Option<AttentionContinuityView>,
    /// Where the host's newest start-time recovery pass stands for this
    /// binding, by the pass's identity, and what it decided for the binding
    /// once it completed. A pass that did not run (`not_run`), one that has
    /// not completed (`in_progress`) and a host that reports no passes
    /// (`unanswered`) are answers of their own: none of them names a
    /// decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_start_pass: Option<AttentionStartPass>,
}

impl GoalAttentionStatus {
    /// The answer of one read: the item and its binding, the store's
    /// reading of the ledger for the binding, and the host's newest start
    /// pass for it.
    pub(crate) fn new(
        item: WorkItemView,
        attention: WorkAttentionBinding,
        reading: AttentionWeighingReading,
        attention_start_pass: AttentionStartPass,
    ) -> Self {
        Self {
            item,
            attention,
            attention_weighing: Some(reading.ledger),
            attention_turn_starts: Some(reading.turn_starts),
            attention_continuity: Some(reading.continuity),
            attention_start_pass: Some(attention_start_pass),
        }
    }
}

/// Who made the write a record's marked revision stands for. A mark is
/// recorded only for a write whose commit names its writer and whose
/// writer is not the binding's own target (another member that pursues
/// the item is another for this record): nobody is called "another"
/// without a name. The tag `writer` says which answer it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "writer", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionMarkedByView {
    /// No write by another is marked on the record.
    NotMarked,
    /// A member, by the owner key its tools write under.
    Member {
        /// The member's owner key.
        owner: WorkOwnerKey,
    },
    /// The host's operator, by principal.
    HostOperator {
        /// The operator's principal, as the host gave it.
        principal: String,
    },
}

/// What the attention weighing ledger answered for one binding. The tag
/// `ledger` says which answer it is; only `row` carries a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "ledger", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionWeighingView {
    /// The store has no weighing ledger: nothing is recorded for any binding
    /// and nothing starts.
    NoLedger,
    /// The store has a weighing ledger of a version this binary does not
    /// know. This binary neither reads nor writes it: it is not "no
    /// ledger", and nothing starts.
    UnknownLedgerVersion {
        /// The version the store records for its ledger.
        version: i64,
    },
    /// The store has a weighing ledger of an earlier version, which a
    /// host's start migrates. Until one has, this binary neither reads nor
    /// writes it: it is not "no ledger", and nothing starts.
    EarlierLedgerVersion {
        /// The version the store records for its ledger.
        version: i64,
    },
    /// The store has a weighing ledger whose head cannot be read. Nothing
    /// is known of its rows from this answer.
    UnreadableLedger,
    /// The store has the ledger and the binding has no row in it: the
    /// binding has no record. It is older than the ledger, or its row is
    /// gone. This is not evidence that no start was attempted.
    NoRow,
    /// The binding has a row and it cannot be read as a record this binary
    /// knows. It is closed: never read as "no record".
    UnreadableRow,
    /// The binding's row.
    Row {
        /// The record's value.
        record: AttentionWeighingRecordValue,
        /// The turn starts committed for this binding.
        starts: u64,
        /// The item revision the record was baselined, weighed or started
        /// at. 0 while the record carries none (never weighed, unresolved).
        /// For an `ended_incomplete` record it is the revision the ended
        /// start was decided at: the item of the same answer carries its
        /// revision now, so a reader sees whether the item moved since.
        item_revision: u64,
        /// The time (`claimed_at`, in milliseconds) of the claim the latest
        /// start was made under: the item's `claimed_at_utc_ms` of that
        /// moment. 0 with no start yet, or for a start made with no claim.
        started_claimed_at_utc_ms: u64,
        /// The marker of unknown effects: the count of the latest start
        /// whose run ended incomplete, `0` for none or once an operator's
        /// act acknowledged it. It is kept through a later start, its
        /// completion and an ordinary reconciliation, so it can stand
        /// beside any record value. While it is not `0` the effects of
        /// that start's run are not known, whatever the record says now.
        incomplete_end_starts: u64,
        /// The item revision at which a write by a named writer other
        /// than the binding's own target
        /// was last marked while a start was outstanding or after it
        /// ended incomplete; `0` for none. `0` beside an `ended_incomplete`
        /// record whose item moved past `item_revision` reads "moved
        /// since, writer not known": a write nobody observed is not
        /// marked, and nothing is inferred for it.
        marked_item_revision: u64,
        /// Who made the write `marked_item_revision` stands for, by name.
        /// `not_marked` exactly while `marked_item_revision` is `0`.
        marked_by: AttentionMarkedByView,
        /// For a start made while an incomplete end stands unacknowledged:
        /// the record value that start was made over (`ended_incomplete`,
        /// `baselined` or `weighed`); `no_record` while no such start
        /// stands. A start that proves to have started nothing puts the
        /// record back there. While such a start is outstanding,
        /// `marked_item_revision` and `marked_by` still say whose write it
        /// was made for.
        started_over_record: AttentionWeighingRecordValue,
        /// The item revision the record stood at when such a start was
        /// made; `0` while no such start stands.
        started_over_item_revision: u64,
        /// The count of the row's writes.
        row_revision: u64,
        /// Whether the ledger's evidence carries the row.
        evidence: AttentionLedgerEvidence,
        /// The machine's verdict for the row in this reading, with the
        /// host's switch on: the record's own reading. It is what a turn
        /// start meets once the host has opted in; `attention_turn_starts`
        /// says whether it has.
        verdict: AttentionWeighingVerdictValue,
        /// The receipts of this binding's reconciliations, in the order
        /// they were made. Empty when its record was never reconciled.
        reconciliations: Vec<AttentionReconciliationView>,
    },
    /// The store behind this service gave no answer: it does not offer the
    /// read (a backend or a wrapper without it), or the read failed.
    /// Nothing is known of a ledger from this answer.
    Unanswered,
}

impl AttentionWeighingView {
    /// The view of a row, from the row's own members, the machine's verdict
    /// for it and the ledger's receipts for its binding.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn row(
        record: attention_dsl::AttentionWeighingRecord,
        starts: u64,
        item_revision: u64,
        started_claimed_at_utc_ms: u64,
        incomplete_end_starts: u64,
        marked_item_revision: u64,
        marked_by: AttentionMarkedByView,
        started_over_record: attention_dsl::AttentionWeighingRecord,
        started_over_item_revision: u64,
        row_revision: u64,
        verdict: attention_dsl::AttentionWeighingVerdict,
        reconciliations: Vec<AttentionReconciliationView>,
    ) -> Self {
        Self::Row {
            record: record.into(),
            starts,
            item_revision,
            started_claimed_at_utc_ms,
            incomplete_end_starts,
            marked_item_revision,
            marked_by,
            started_over_record: started_over_record.into(),
            started_over_item_revision,
            row_revision,
            evidence: AttentionLedgerEvidence::of(verdict),
            verdict: verdict.into(),
            reconciliations,
        }
    }
}

/// One record that still carries the marker of an incomplete end nobody
/// acknowledged: the row's own members, as they are stored. What a turn
/// start would meet for it, the item's revision now and its receipts are
/// the goal status read's for the named binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AttentionIncompleteEndRecordView {
    /// The binding the record is of.
    pub binding_id: WorkAttentionBindingId,
    /// The item the row names for its binding.
    pub item_id: WorkItemId,
    /// The record's value now. It is `ended_incomplete` while the record
    /// still stands at the ended start, and any other value once a later
    /// start, its completion or an ordinary reconciliation moved it on.
    pub record: AttentionWeighingRecordValue,
    /// The turn starts committed for the binding.
    pub starts: u64,
    /// The item revision the record stands at.
    pub item_revision: u64,
    /// The marker: the count of the start whose run ended incomplete.
    /// Never `0` in this list.
    pub incomplete_end_starts: u64,
    /// The item revision of a marked write by a named writer other than
    /// the binding's own target; `0` for none.
    pub marked_item_revision: u64,
    /// Who made that write, by name; `not_marked` exactly while
    /// `marked_item_revision` is `0`.
    pub marked_by: AttentionMarkedByView,
    /// The ledger epoch of the row's last write. An acknowledgment is
    /// taken only for a row of the ledger's own epoch.
    pub record_epoch: u64,
}

/// The records of one realm and namespace that still carry an
/// unacknowledged incomplete end, as one snapshot of the store gave them.
/// The tag `ledger` says which answer it is. A record is listed by its
/// stored marker and by nothing else: a record that was acknowledged is
/// not listed, and no record is listed for any other reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "ledger", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionIncompleteEndsView {
    /// The store has no weighing ledger: no record exists.
    NoLedger,
    /// The store has a weighing ledger of a version this binary does not
    /// know, and reads none of its rows.
    UnknownLedgerVersion {
        /// The version the store records for its ledger.
        version: i64,
    },
    /// The store has a weighing ledger of an earlier version, which a
    /// host's start migrates. Until one has, this binary reads none of its
    /// rows.
    EarlierLedgerVersion {
        /// The version the store records for its ledger.
        version: i64,
    },
    /// The store has a weighing ledger whose head cannot be read. Nothing
    /// is known of its rows from this answer.
    UnreadableLedger,
    /// The ledger's rows of the realm and namespace were read.
    Read {
        /// The ledger's epoch.
        ledger_epoch: u64,
        /// The records that carry the marker, ordered by binding id.
        records: Vec<AttentionIncompleteEndRecordView>,
        /// The bindings whose row cannot be read as a record this binary
        /// knows, ordered by binding id. Whether such a row carries the
        /// marker is not known: it is neither listed above nor clear.
        unreadable_rows: Vec<String>,
    },
    /// The store behind this service gave no answer: it does not offer the
    /// read. Nothing is known of any record from this answer.
    Unanswered,
}

impl AttentionIncompleteEndRecordView {
    /// The view of one row that carries the marker, from the row's own
    /// members.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        binding_id: WorkAttentionBindingId,
        item_id: WorkItemId,
        record: attention_dsl::AttentionWeighingRecord,
        starts: u64,
        item_revision: u64,
        incomplete_end_starts: u64,
        marked_item_revision: u64,
        marked_by: AttentionMarkedByView,
        record_epoch: u64,
    ) -> Self {
        Self {
            binding_id,
            item_id,
            record: record.into(),
            starts,
            item_revision,
            incomplete_end_starts,
            marked_item_revision,
            marked_by,
            record_epoch,
        }
    }
}
