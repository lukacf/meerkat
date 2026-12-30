use super::OptionValueExt;
use meerkat_machine_dsl::machine;

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct WorkAttentionBindingKey(pub String);

/// Attention stance the binding was provisioned with. A raw binding fact the
/// shell extracts (no shell decision); the machine owns the permission POLICY
/// that maps `(mode, delegated_authority)` to the projected authority verdict.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkAttentionMode {
    #[default]
    Pursue,
    Coordinate,
    Review,
    Falsify,
    Judge,
    Observe,
}

/// Delegated closure authority the binding was provisioned with. A raw binding
/// fact the shell extracts; the machine owns the permission POLICY.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionDelegatedAuthority {
    #[default]
    AddEvidence,
    CloseOwnReviewItem,
    RequestClosure,
    CloseIfPolicyAllows,
}

/// Where a binding's attention weighing record stands. `NoRecord` is the init
/// value and claims nothing: a binding with no record is never called owed.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionWeighingRecord {
    #[default]
    NoRecord,
    NeverWeighed,
    Baselined,
    Weighed,
    Started,
    /// The binding was created while an earlier binding it concerns left a
    /// start unresolved. Nothing is owed, no mark is taken and nothing
    /// starts; it leaves only by a reconciliation.
    Unresolved,
    /// The record's latest start ended without completing after a request
    /// for it was staged: what the run did is not known. The started
    /// revision, the count and the claim the start was made under are
    /// kept. Nothing is weighed and nothing starts for that revision
    /// again; a turn is owed only once a write by a named writer other
    /// than the binding's target is on record past it, and the record
    /// leaves otherwise only by a reconciliation.
    EndedIncomplete,
}

/// The machine's verdict over a binding's weighing record, the item's
/// revision and the claim observation the store supplies.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionWeighingVerdict {
    #[default]
    NoRecord,
    Owed,
    UpToDate,
    NotActive,
    Started,
    ClaimLost,
    ClaimChanged,
    /// The record is of an older ledger epoch, names another item or target
    /// than its binding's, or stands at a revision ahead of the item's.
    Untrusted,
    /// The record is unresolved: an earlier start was left behind.
    Unresolved,
    /// The host has not opted in to starting attention turns: whatever the
    /// record says, nothing starts.
    OptedOut,
    /// The host's continuity witness does not carry the ledger: whatever
    /// the record says, nothing starts until a declared restore sets the
    /// witness in place again and the record is reconciled.
    ContinuityNotCarried,
    /// An incomplete end, with effects unknown, stands unacknowledged and
    /// no write by a named writer other than the binding's target is on
    /// record past the revision the record stands at: nothing starts. It
    /// is answered for a record whose latest start ended incomplete, and
    /// for a record that was reconciled or weighed since while the end's
    /// marker stands.
    EndedIncomplete,
}

/// Which fact the store holds when it writes a binding's first weighing
/// record. The store sets it inside the transaction that creates the
/// binding, or when it adopts a binding older than the ledger; no caller
/// supplies it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionWeighingOrigin {
    /// The binding is created and no earlier binding it concerns leaves a
    /// start unresolved.
    #[default]
    BindingCreated,
    /// The binding is created while an earlier binding it concerns stands at
    /// a start with no completion, has no record, or has a record the store
    /// does not trust; or the binding itself is older than the ledger and
    /// is adopted with no record of its own.
    EarlierStartUnresolved,
}

/// Who made a new attention binding, as the authenticated operation that
/// made it says. The store hands it to the machine as the creating act was
/// given it; it is never read from a request's own fields.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionBindingCreator {
    /// The creating act did not say: nothing is owed by the creation.
    #[default]
    NotStated,
    /// The binding's own target made it, in its own turn.
    Target,
    /// Somebody other than the binding's target made it: a host, a person
    /// or another member.
    AnotherThanTheTarget,
}

/// Whether the host grants the act that reconciles an attention weighing
/// record. The store hands it to the machine as it was given; what backs a
/// grant is the host's to decide and is not decided here.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReconciliationGrant {
    /// No grant: the reconciliation is refused.
    #[default]
    NotGranted,
    /// A host operator's attributed act.
    HostOperator,
}

/// What a reconciliation reaches for. The store hands it to the machine as
/// the actor gave it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReconciliationScope {
    /// One record the actor names and judges: any record a reconciliation
    /// takes, a standing start included.
    #[default]
    NamedRecord,
    /// One of the records a ledger left behind a boundary (an opt-in over
    /// older goals, a declared restore): unresolved records and records the
    /// ledger's evidence does not carry. A record started in the ledger's
    /// current epoch is an attempt whose end only its own actor can judge,
    /// and is refused here.
    RecordsBehindTheBoundary,
}

/// What the machine answers when asked whether one attempt (a binding and
/// the count its start brought the record to) is still the binding's
/// outstanding start and may be handed over again.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionAttemptVerdict {
    /// The record is carried by the ledger's evidence and is not started at
    /// this attempt's count: the turn ended, its start was withdrawn or
    /// reconciled, or the record moved on. The attempt is no longer
    /// outstanding and nothing is handed over.
    NotThisAttempt,
    /// The attempt is the outstanding start, and the hand-over target that
    /// is offered now is not the one the start was recorded for: nothing is
    /// handed over and the record waits for its reconciliation.
    AnotherTarget,
    /// The attempt is the outstanding start for the same target, and the
    /// caller states no de-duplication: whether the first hand-over arrived
    /// is not known, so it is not handed over again.
    DoNotResubmit,
    /// The attempt is the outstanding start for the same target and the
    /// caller states a de-duplication that holds for that target: the same
    /// attempt may be handed over again. No start is recorded.
    HandOverAgain,
    /// The attempt is the outstanding start, and the record's claim is lost
    /// as the weighing classification reads it (the target's lease ended,
    /// the target released a claim the record was bound to, or another
    /// owner holds the item): handing it over again could start the turn
    /// beside another owner's claim, so nothing is handed over and the
    /// record waits for its end or its reconciliation.
    ClaimLost,
    /// Nothing is said about the attempt: the binding is not Active, the
    /// host has not opted in, continuity is not carried or the ledger's
    /// evidence does not carry the record. Nothing is handed over, and the
    /// attempt is not thereby known to be over. It is the default: the one
    /// answer that claims nothing.
    #[default]
    Closed,
}

/// The de-duplication a caller states it relies on when it asks whether an
/// attempt may be handed over again. The store hands it to the machine as
/// it was given; what backs the statement is the caller's to show.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionHandoverDeduplication {
    /// Nothing is stated: an attempt is never handed over again.
    #[default]
    NotStated,
    /// The hand-over target takes one input per attempt, durably, across a
    /// restart: a second hand-over of the same attempt to the same target
    /// runs nothing.
    DurableForTheTarget,
}

/// How the run of a started attention turn ended, as the runtime's durable
/// terminal receipt of the input bound to that start says it. The store
/// hands it to the machine as it was given. A receipt that is missing,
/// unreadable or of another input is "none on record": nothing is taken
/// from missing evidence.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionRunTerminal {
    /// No terminal is on record for the start.
    #[default]
    NoneOnRecord,
    /// The run completed: it is settled by its completion only.
    Completed,
    /// The run ended without completing: it was abandoned or refused
    /// after a stop or a kill.
    EndedWithoutCompleting,
}

/// Whether the write a mark is sent for has a named writer, as the store
/// read it from the origin of the commit, inside that write's own
/// transaction. The origin is set by the host on the service a write is
/// made through and is never read from a request or from stored text. Only
/// the positive value says anything: a commit whose origin names nobody is
/// "not stated". The positive value is never given without the writer's
/// name: the store takes the two together, keeps the name beside the
/// marked revision, and tells the machine whether that writer is the
/// binding's own target. Every named writer that is not the binding's
/// target is another for its record, whatever else it holds of the item;
/// the target's own write is never sent as a mark: the store tells it as
/// the writer's own write (`WeighAttentionPursuerWrite`).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionWriteAttribution {
    /// Nothing is said of who wrote.
    #[default]
    NotStated,
    /// The commit's origin names a writer (a member's owner key or the
    /// host operator's principal). Whether that writer is the binding's
    /// own target is a second fact, told beside this one.
    AnotherThanAPursuer,
}

/// Why a continuity observation answered as it did. A ledger is carried
/// only by `Carried`; the other two say which comparison closed it. The
/// witness is compared first: a ledger the witness does not carry answers
/// `NotCarriedByTheWitness` whatever the store reads, as it did before the
/// store was compared at all, and `StoreWrittenPast` is answered only for a
/// ledger the witness carries.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionContinuityCause {
    /// The host's witness does not carry the ledger: it names another
    /// ledger or none, or its epoch or one of its two counts differs from
    /// the ledger's.
    #[default]
    NotCarriedByTheWitness,
    /// The store is level with the ledger's record of it and the host's
    /// witness carries the ledger.
    Carried,
    /// The host's witness carries the ledger, and the store's event
    /// sequence is not the one the ledger last recorded, or the ledger
    /// holds no record of it: a writer that knows no ledger wrote the
    /// store.
    StoreWrittenPast,
}

machine! {
    machine WorkAttentionLifecycleMachine {
        version: 2,
        rust: "self" / "catalog::dsl::work_attention_lifecycle",

        state {
            lifecycle_phase: WorkAttentionLifecycleState,
            revision: u64,
            paused_until_utc_ms: Option<u64>,
            superseded_by_binding_key: Option<WorkAttentionBindingKey>,
            terminal_at_utc_ms: Option<u64>,
            // The attention weighing record: whether a turn is owed for the
            // item's revision, the claim the record is bound to (0 = never
            // bound), the turn starts committed for this binding and the claim
            // the latest start was made under (0 = made with no claim); the
            // count of the latest start that ended incomplete with effects
            // unknown (0 = none, or acknowledged) and the item's revision at
            // which a write by a named writer other than the binding's
            // target was last marked while
            // a start was outstanding or after it ended incomplete (0 =
            // none); and, for a start made while an incomplete end stands
            // unacknowledged, the record value and the revision that start
            // was made over (no record and 0 = no such start stands); and
            // the revision through which the store recorded a started
            // turn's own writes (0 = none). These ten members are not part
            // of the stored binding: the wire struct below does not carry
            // them.
            weighing_record: Enum<AttentionWeighingRecord>,
            weighed_item_revision: u64,
            bound_claimed_at_utc_ms: u64,
            weighing_starts: u64,
            started_claimed_at_utc_ms: u64,
            incomplete_end_starts: u64,
            marked_item_revision: u64,
            started_over_record: Enum<AttentionWeighingRecord>,
            started_over_item_revision: u64,
            // The item's revision through which the store recorded the
            // started turn's own writes, in an unbroken chain from the
            // started revision: every revision above the started one up
            // to it was written by the binding's own target, each recorded
            // inside that write's own transaction. 0 = none recorded. It
            // is 0 whenever the record is not "started".
            own_writes_through_item_revision: u64,
        }

        init(Active) {
            revision = 1,
            paused_until_utc_ms = None,
            superseded_by_binding_key = None,
            terminal_at_utc_ms = None,
            weighing_record = AttentionWeighingRecord::NoRecord,
            weighed_item_revision = 0,
            bound_claimed_at_utc_ms = 0,
            weighing_starts = 0,
            started_claimed_at_utc_ms = 0,
            incomplete_end_starts = 0,
            marked_item_revision = 0,
            started_over_record = AttentionWeighingRecord::NoRecord,
            started_over_item_revision = 0,
            own_writes_through_item_revision = 0,
        }

        terminal [Superseded, Stopped]

        phase WorkAttentionLifecycleState {
            Active,
            Paused,
            Superseded,
            Stopped,
        }

        input WorkAttentionLifecycleInput {
            Pause { expected_revision: u64, until_utc_ms: Option<u64> },
            Resume { expected_revision: u64 },
            Supersede { expected_revision: u64, superseded_by_binding_key: WorkAttentionBindingKey, at_utc_ms: u64 },
            Stop { expected_revision: u64, at_utc_ms: u64 },
            // Attention-projection eligibility classification. The shell extracts
            // only the raw wall-clock `now_utc_ms` (a pure observation) and feeds
            // it here; this machine owns the eligibility POLICY — including the
            // Paused deadline-elapsed rule (`paused_until <= now`) — over its own
            // lifecycle_phase + paused_until_utc_ms and emits the verdict. The
            // shell mirrors the emitted `AttentionEligibilityClassified.eligible`
            // and fails closed without a verdict; it decides nothing.
            ClassifyAttentionEligibility { now_utc_ms: u64 },
            // Projected-authority permission classification. The shell extracts
            // the raw binding facts (`mode`, `delegated_authority`); this machine
            // owns the COMPLETE per-stance tool-admission POLICY that maps them to
            // the projected authority capability bits and emits
            // `AttentionAuthorityClassified`. The attention-scoped tool surface is
            // a pure tool-name -> capability-bit decoder over the emitted bits
            // (no per-mode allow-set of its own) and fails closed without a
            // verdict.
            ClassifyAttentionAuthority {
                mode: Enum<WorkAttentionMode>,
                delegated_authority: Enum<AttentionDelegatedAuthority>,
            },
            // Attention weighing. `claim_held_elsewhere` is a raw observation
            // like the three claim values: whether the item carries a claim
            // under an owner key that is not the binding's target's,
            // whatever that claim's lease says.
            //
            // The three claim values are raw observations
            // the STORE supplies in the same transaction as everything else
            // the input is given, never a caller: `claimed_at_utc_ms` is the
            // item's claim time when the item is claimed under the binding's
            // target owner key, else 0; `lease_expires_at_utc_ms` is that
            // claim's lease end, 0 when there is none; `now_utc_ms` is the
            // store's clock. This machine owns what they mean: whether the
            // claim is live, whether the record's claim stands, and so
            // whether a turn is owed and may start.
            //
            // The three evidence values are raw observations too, read by
            // the store from the ledger in that same transaction: the epoch
            // the record's row was written in, the ledger's current epoch,
            // and whether the row names this binding's item and target. This
            // machine owns what they mean: a record of another epoch, a
            // record that names another item or target, and a record whose
            // revision is ahead of the item's are not trusted, and nothing
            // is weighed, marked, bound, started or completed on a record
            // that is not trusted.
            //
            // `turn_starts_enabled` is the host's switch as the caller read
            // it from configuration: starting attention turns is opt-in.
            // It is a raw fact like the others; this machine owns what it
            // means: while it is off no start has an arm.
            //
            // `continuity_carried` is the machine's own answer to
            // `ObserveAttentionContinuity`, which the store asks in the
            // same transaction and hands back: on a ledger the witness does
            // not carry no start has an arm, and no completion, withdrawal
            // or reconciliation either, so nothing leaves "started" or
            // "unresolved" there and no later resolution can bring the two
            // counts of resolutions level again after the state was put
            // back. The resolutions still do not ask the switch.
            ClassifyAttentionWeighing {
                item_revision: u64,
                claimed_at_utc_ms: u64,
                lease_expires_at_utc_ms: u64,
                now_utc_ms: u64,
                claim_held_elsewhere: bool,
                turn_starts_enabled: bool,
                continuity_carried: bool,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
            },
            // A dependency can close without advancing the dependent item's
            // revision. Only the store's own committed close supplies a cause.
            // Reconsider the record on a copy inside a start decision. A hint
            // contributes none of these facts.
            ObserveDependencyReady {
                expected_revision: u64,
                item_revision: u64,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
                continuity_carried: bool,
                turn_starts_enabled: bool,
                pursues: bool,
                still_ready: bool,
                latest_sequence: u64,
                covered_sequence: u64,
                started_sequence: u64,
            },
            // Only the same resolution that withdrew a start without
            // admission can supply its saved baseline. Reinstating that
            // baseline prevents a later blocker from being bypassed as
            // though an ordinary write were still owed.
            // The ordinary withdrawal clears the store's proof of a chain
            // of own writes. Carry its pre-withdrawal value into the same
            // transaction's restore step. Zero means there was no chain.
            RestoreUnadmittedDependency {
                started_revision: u64,
                recorded_own_revision: u64,
                observed_item_revision: u64,
                starts: u64,
                prior: Enum<AttentionWeighingRecord>,
                captured_sequence: u64,
                covered_sequence: u64,
                latest_sequence: u64,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
                continuity_carried: bool,
            },
            // The unweighed mark. `item_revision` is the item's revision as
            // the store reads it with the claim: a mark reopens nothing at a
            // revision the record already stands at. `written_by` is who
            // made the write the mark is sent for, as the store read it
            // from the commit's origin. The unweighed mark does not ask it.
            // On a record at "started" and on a record whose start ended
            // incomplete a mark is taken only when it says the write was
            // another's than the binding's target's: that mark is what owes
            // a turn after an incomplete end, so it is never taken on a
            // caller's choice of verb alone. `writer_is_the_bindings_target`
            // is the store's comparison of the named writer with the
            // binding's own target, made where the ledger holds that key:
            // a writer that is the target is never another, whatever the
            // mark says.
            MarkAttentionUnweighed {
                expected_revision: u64,
                item_revision: u64,
                claimed_at_utc_ms: u64,
                lease_expires_at_utc_ms: u64,
                now_utc_ms: u64,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
                written_by: Enum<AttentionWriteAttribution>,
                writer_is_the_bindings_target: bool,
            },
            // A write to the item by the binding's own target, as the store
            // tells it inside that write's own transaction, once for each
            // revision the write made and in their order. Nobody tells it
            // after a commit. `written_item_revision` is the revision the
            // write left the item at and `item_revision` the item's
            // revision as the store reads it. The machine cannot know who
            // wrote: that the writer is the binding's target is the
            // store's comparison of the commit's origin with the target,
            // and that nobody else wrote in between is the item's own
            // compare-and-set.
            WeighAttentionPursuerWrite {
                expected_revision: u64,
                item_revision: u64,
                written_item_revision: u64,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
            },
            // The bind of a record to the target's live claim, inside a
            // decision. `continuity_carried` is the machine's own answer to
            // the continuity observation of the same decision: a record is
            // bound for a start, and nothing starts on a ledger the host's
            // witness does not carry.
            BindAttentionClaim {
                item_revision: u64,
                claimed_at_utc_ms: u64,
                lease_expires_at_utc_ms: u64,
                now_utc_ms: u64,
                continuity_carried: bool,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
            },
            // The committed start of an attention turn. `offered_starts` is
            // the count the hand-over was offered under: a start commits only
            // for the current count, so one offer starts at most one turn.
            // The last member is a raw observation of the store, which
            // keeps it beside the record; it is no state of this machine,
            // which only refuses a start past the limit. `exchange_depth`:
            // the place this start would have in a chain of turns that
            // answer each other's writes. It is 1 for a turn owed by a
            // write that a member pursuing the item made outside any turn,
            // one more than the writing turn's own depth for a turn owed
            // by such a member's write made inside its turn, and 0 for a
            // turn no such write owes.
            RecordAttentionTurnStart {
                expected_revision: u64,
                projected_item_revision: u64,
                item_revision: u64,
                offered_starts: u64,
                claimed_at_utc_ms: u64,
                lease_expires_at_utc_ms: u64,
                now_utc_ms: u64,
                claim_held_elsewhere: bool,
                turn_starts_enabled: bool,
                continuity_carried: bool,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
                exchange_depth: u64,
            },
            // `item_revision` is the revision the completed turn was started
            // at, as the completion names it; `observed_item_revision` is
            // the item's revision as the store reads it now. It carries no
            // binding revision: a turn that ran did end, whatever was done
            // to its binding meanwhile, and its identity is the started
            // revision and the count. `weighed_through_item_revision` is
            // what the turn's caller says of how far the turn's own writes
            // took the item. It is kept in the input and decides nothing:
            // no arm reads it. A completion leaves the record at what the
            // store itself recorded of the turn's own writes, and keeps a
            // mark past the started revision.
            RecordAttentionTurnCompleted {
                item_revision: u64,
                offered_starts: u64,
                observed_item_revision: u64,
                weighed_through_item_revision: u64,
                continuity_carried: bool,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
            },
            // The first record of a binding. Only the store sends it, and
            // only for a binding with no record: inside the transaction that
            // creates the binding, or, for a binding older than the ledger,
            // when the store adopts it, and then only as unresolved.
            // `origin` is the fact the store holds there and `item_revision`
            // the item's revision as that transaction reads it. No caller's
            // word brings a record into being. `creator` says who made the
            // binding, as the authenticated creating operation says it, and
            // `mode` is the binding's mode: a new binding that pursues its
            // item and was made by another than its target owes its first
            // turn at once; every other new binding owes nothing until its
            // item moves.
            InitializeAttentionWeighing {
                origin: Enum<AttentionWeighingOrigin>,
                item_revision: u64,
                creator: Enum<AttentionBindingCreator>,
                mode: Enum<WorkAttentionMode>,
                // The record of the binding this one replaces, as its ledger
                // row holds it in the same transaction ("no record" and zero
                // when nothing is replaced): a turn the replaced binding was
                // owed and never started passes to its replacement.
                replaced_record: Enum<AttentionWeighingRecord>,
                replaced_weighed_item_revision: u64,
            },
            // The reconciliation of an attempt nobody can account for: a
            // record at "started" whose completion never comes, or an
            // "unresolved" record; and of a record the ledger's evidence
            // does not carry because it is of an older epoch or ahead of its
            // item. It is an attributed act of its own, never
            // a consequence of another: abandoning a binding, replacing it
            // or releasing a claim reconciles nothing. `grant` is the host's
            // word that the actor may do it. `fenced_item_revision` is the
            // item's revision the actor read and names, `item_revision` the
            // item's revision as the store reads it in the same transaction,
            // and `offered_starts` the count of the attempt the actor names.
            // The machine refuses a reconciliation with no grant, one whose
            // fence is not the item's revision and one that names another
            // attempt than the record's. `scope` is what the actor reaches
            // for: under the scope of the records behind a boundary the
            // machine also refuses a record started in the current epoch.
            // The withdrawal of a start whose hand-over was refused. The
            // store sends it only when the admission that was to take the
            // turn answered, in the same call, that it did not take it: the
            // attempt then started nothing. It names the start exactly (the
            // revision it was decided at and the count it was offered
            // under). An error, a timeout or a cut says nothing of the kind,
            // and nothing is withdrawn then. The last four members are the
            // item's claim in the target's key as the store reads it with
            // the withdrawal. They are read only for a start made while an
            // incomplete end stands unacknowledged: its mark is put back
            // only while the claim it was made under stands.
            WithdrawAttentionTurnStart {
                item_revision: u64,
                offered_starts: u64,
                observed_item_revision: u64,
                continuity_carried: bool,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
                claimed_at_utc_ms: u64,
                lease_expires_at_utc_ms: u64,
                now_utc_ms: u64,
                claim_held_elsewhere: bool,
            },
            ReconcileAttentionWeighing {
                expected_revision: u64,
                item_revision: u64,
                fenced_item_revision: u64,
                offered_starts: u64,
                grant: Enum<AttentionReconciliationGrant>,
                scope: Enum<AttentionReconciliationScope>,
                continuity_carried: bool,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
                // The operator's own word that this act acknowledges an
                // incomplete end: `offered_starts` then names the count of
                // the start that ended incomplete. Only an act that says
                // so clears the marker of that end; an act that does not
                // say so never does.
                acknowledges_incomplete_end: bool,
            },
            // The ask whether one attempt is still the binding's outstanding
            // start and may be handed over again. It changes nothing.
            // `attempt_starts` is the count the attempt's start brought the
            // record to. `handover_target_is_recorded` is a raw observation
            // of the store's: the target that is offered now is the one the
            // ledger recorded with that start. `deduplication` is what the
            // caller states it relies on. The other values are the ones a
            // classification takes.
            ClassifyAttentionAttempt {
                attempt_starts: u64,
                handover_target_is_recorded: bool,
                deduplication: Enum<AttentionHandoverDeduplication>,
                item_revision: u64,
                claimed_at_utc_ms: u64,
                lease_expires_at_utc_ms: u64,
                now_utc_ms: u64,
                claim_held_elsewhere: bool,
                turn_starts_enabled: bool,
                continuity_carried: bool,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
            },
            // The continuity observation, as raw values: whether the host's
            // witness names this ledger (false when it is absent,
            // unreadable, another ledger's or unseated), the witness's
            // epoch, its count of committed starts and its count of
            // committed resolutions, and the ledger's own epoch and two
            // counts, read by the store in the transaction of the act that
            // needs the answer. This machine owns the comparison, and makes
            // it for this one input: the other inputs take its answer.
            // The last two members are of the store itself and not of the
            // witness: `store_sequence` is the store's event sequence as
            // that transaction reads it (every write of an item, a binding,
            // an edge or an execution binding appends an event, whichever
            // build makes it), and `ledger_store_seen` is the sequence the
            // ledger's head last recorded, which only a writer that holds
            // the witness moves, in the transaction of its own write. No
            // value says that the head never recorded one. A store that is
            // not level with that record was written by a writer that
            // knows no ledger, and is carried by nothing.
            ObserveAttentionContinuity {
                witness_names_ledger: bool,
                witness_epoch: u64,
                ledger_epoch: u64,
                witness_starts: u64,
                ledger_starts: u64,
                witness_resolutions: u64,
                ledger_resolutions: u64,
                ledger_store_seen: Option<u64>,
                store_sequence: u64,
            },
            // The end of a started turn's run that did not complete, as
            // raw facts. `item_revision` is the revision the start was
            // decided at and `offered_starts` the count it was offered
            // under, as the completion and the withdrawal name a start;
            // `observed_item_revision` is the item's revision as the store
            // reads it now. The other three are the runtime's durable
            // terminal receipt as the caller read it:
            // `receipt_names_the_start` says that the receipt is of the
            // input whose key is this start's attempt identity, `terminal`
            // how that input ended, and `stage_attempts` the runtime's
            // count of stage attempts for it. This machine owns what they
            // mean: with any stage attempt the effects are unknown; with
            // none, positively, the attempt started nothing. The last four
            // members are the item's claim in the target's key as the store
            // reads it with the end, read as the withdrawal reads them.
            RecordAttentionTurnEnded {
                item_revision: u64,
                offered_starts: u64,
                observed_item_revision: u64,
                terminal: Enum<AttentionRunTerminal>,
                stage_attempts: u64,
                receipt_names_the_start: bool,
                continuity_carried: bool,
                record_epoch: u64,
                ledger_epoch: u64,
                record_names_binding: bool,
                claimed_at_utc_ms: u64,
                lease_expires_at_utc_ms: u64,
                now_utc_ms: u64,
                claim_held_elsewhere: bool,
            },
        }

        effect WorkAttentionLifecycleEffect {
            AttentionPaused { revision: u64 },
            AttentionResumed { revision: u64 },
            AttentionSuperseded { revision: u64 },
            AttentionStopped { revision: u64 },
            AttentionEligibilityClassified { eligible: bool },
            AttentionAuthorityClassified {
                can_get: bool,
                can_add_evidence: bool,
                can_release: bool,
                can_update: bool,
                can_block: bool,
                can_create: bool,
                can_link: bool,
                can_link_parent: bool,
                can_link_related: bool,
                can_link_derived_from: bool,
                can_close_own_review_item: bool,
                can_close_if_policy_allows: bool,
            },
            AttentionWeighingClassified { verdict: Enum<AttentionWeighingVerdict> },
            AttentionWeighingRecorded { record: Enum<AttentionWeighingRecord>, item_revision: u64 },
            AttentionClaimBound { claimed_at_utc_ms: u64 },
            AttentionWeighingReconciled { item_revision: u64, starts: u64 },
            AttentionAttemptClassified { verdict: Enum<AttentionAttemptVerdict> },
            // `carried` is true for the cause `Carried` and for no other.
            AttentionContinuityObserved { carried: bool, cause: Enum<AttentionContinuityCause> },
            AttentionAnothersWriteMarked { item_revision: u64 },
            // `kept_marked_item_revision` is the revision of the write by a
            // named writer that was marked when the acknowledgment was
            // taken and that it kept owed; 0 when it kept none and left the
            // record baselined at the item's revision.
            AttentionIncompleteEndAcknowledged { starts: u64, kept_marked_item_revision: u64 },
            // The acknowledgment was asked while a later start of the
            // binding is outstanding and was not taken: nothing changed.
            // `outstanding_starts` is the count of that start. Its
            // completion, its end or its ordinary reconciliation comes
            // first.
            AttentionIncompleteEndAcknowledgmentDeferred { outstanding_starts: u64 },
        }

        // Adversarial stances must never gain closure authority over the item
        // they inspect; this is the core of the projected-authority POLICY.
        helper attention_is_adversarial(mode: WorkAttentionMode) -> bool {
            mode == WorkAttentionMode::Review
                || mode == WorkAttentionMode::Falsify
                || mode == WorkAttentionMode::Observe
        }

        // Reading the attention item is permitted in every stance, including the
        // read-only Observe stance.
        helper attention_can_get(mode: WorkAttentionMode) -> bool {
            mode == WorkAttentionMode::Pursue
                || mode == WorkAttentionMode::Coordinate
                || mode == WorkAttentionMode::Review
                || mode == WorkAttentionMode::Falsify
                || mode == WorkAttentionMode::Judge
                || mode == WorkAttentionMode::Observe
        }

        helper attention_can_add_evidence(mode: WorkAttentionMode) -> bool {
            mode != WorkAttentionMode::Observe
        }

        // Releasing the active claim on the attention item is a Pursue-stance
        // mutation only.
        helper attention_can_release(mode: WorkAttentionMode) -> bool {
            mode == WorkAttentionMode::Pursue
        }

        // Mutating the attention item's own fields is permitted while pursuing or
        // coordinating it.
        helper attention_can_update(mode: WorkAttentionMode) -> bool {
            mode == WorkAttentionMode::Pursue || mode == WorkAttentionMode::Coordinate
        }

        // Blocking the attention item is a Pursue-stance mutation only.
        helper attention_can_block(mode: WorkAttentionMode) -> bool {
            mode == WorkAttentionMode::Pursue
        }

        // Decomposing the attention item by creating child work is a
        // Coordinate-stance authority.
        helper attention_can_create(mode: WorkAttentionMode) -> bool {
            mode == WorkAttentionMode::Coordinate
        }

        // Wiring the attention item into the graph (parent/related/derived_from
        // edges) is a Coordinate-stance authority.
        helper attention_can_link(mode: WorkAttentionMode) -> bool {
            mode == WorkAttentionMode::Coordinate
        }

        // Which edge kinds an attention-scoped link may create is itself a
        // machine-owned admission verdict over the attention stance, emitted as
        // typed per-kind capability bits. The machine never names domain
        // edge-kind strings; the shell mechanically maps a parsed edge kind to
        // its bit and fails closed for any kind without a bit (today: Blocks and
        // Supersedes carry no bit, so they are denied). Each kind is permitted
        // exactly when an attention-scoped link is reachable at all — i.e. the
        // Coordinate stance that owns graph wiring — preserving the pre-fold
        // fixed allow-list of parent/related/derived_from.
        helper attention_can_link_parent(mode: WorkAttentionMode) -> bool {
            attention_can_link(mode)
        }

        helper attention_can_link_related(mode: WorkAttentionMode) -> bool {
            attention_can_link(mode)
        }

        helper attention_can_link_derived_from(mode: WorkAttentionMode) -> bool {
            attention_can_link(mode)
        }

        helper attention_can_close_own_review_item(
            mode: WorkAttentionMode,
            delegated_authority: AttentionDelegatedAuthority
        ) -> bool {
            (mode == WorkAttentionMode::Review || mode == WorkAttentionMode::Falsify)
                && delegated_authority == AttentionDelegatedAuthority::CloseOwnReviewItem
        }

        helper attention_can_close_if_policy_allows(
            mode: WorkAttentionMode,
            delegated_authority: AttentionDelegatedAuthority
        ) -> bool {
            delegated_authority == AttentionDelegatedAuthority::CloseIfPolicyAllows
                && attention_is_adversarial(mode) == false
        }

        // The claim observation's meaning, stated once. A claim is live when
        // the item is claimed in the binding's target owner key and its lease
        // has not ended by the store's clock: the complement of the item
        // machine's own lapse test (`lease <= now`). A lapsed lease is not
        // the item's claim whether or not anybody observed the lapse. It is
        // written as one conditional, not a conjunction, so that an arm
        // guarded by it and an arm guarded by its negation carry the same
        // test: the same-trigger exclusivity contract reads the two as
        // complements.
        helper attention_claim_live(
            claimed_at_utc_ms: u64,
            lease_expires_at_utc_ms: u64,
            now_utc_ms: u64
        ) -> bool {
            if claimed_at_utc_ms > 0 {
                lease_expires_at_utc_ms == 0 || lease_expires_at_utc_ms > now_utc_ms
            } else {
                false
            }
        }

        // Whether the host's continuity witness carries the ledger: it names
        // this ledger, is of the ledger's epoch and counts as many committed
        // starts and as many committed resolutions as the ledger does.
        // Written as one conditional so that an
        // arm guarded by it and the arm guarded by its negation carry the
        // same test.
        helper attention_continuity_carried(
            witness_names_ledger: bool,
            witness_epoch: u64,
            ledger_epoch: u64,
            witness_starts: u64,
            ledger_starts: u64,
            witness_resolutions: u64,
            ledger_resolutions: u64
        ) -> bool {
            if witness_names_ledger == true {
                witness_epoch == ledger_epoch
                    && witness_starts == ledger_starts
                    && witness_resolutions == ledger_resolutions
            } else {
                false
            }
        }

        // Whether the store is level with the ledger's record of it: the
        // head holds a value and that value is the store's event sequence.
        // A head with no value is never level. One comparison of two
        // options, so that the arms guarded by it and the arm guarded by
        // its negation carry the same test.
        helper attention_store_level(
            ledger_store_seen: Option<u64>,
            store_sequence: u64
        ) -> bool {
            ledger_store_seen == Some(store_sequence)
        }

        // The record's claim is not lost when the target holds a live claim,
        // or when nothing says a claim was or is there: the record was never
        // bound, the item carries no claim of the target (not even a lapsed
        // one) and no other owner key holds the item. Its negation is the
        // lost claim: the target holds no live claim and the record is bound
        // (its claim was released, lapsed or passed on), or the item still
        // carries the target's own lapsed claim, or another owner key holds
        // the item. Beside another owner's claim nothing is weighed and
        // nothing starts, whether or not the record was ever bound. The lost
        // claim has no helper of its own: its arm is guarded by this one's
        // negation, so the two cannot drift apart.
        helper attention_claim_not_lost(
            bound_at_utc_ms: u64,
            claimed_at_utc_ms: u64,
            lease_expires_at_utc_ms: u64,
            now_utc_ms: u64,
            claim_held_elsewhere: bool
        ) -> bool {
            attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
                || (bound_at_utc_ms == 0
                    && claimed_at_utc_ms == 0
                    && claim_held_elsewhere == false)
        }

        // The record's claim stands when the record was never bound and the
        // item is claimed by nobody (the target holds no claim, live or
        // lapsed, and no other owner key holds the item: an unclaimed item
        // is weighed as it is without a claim), or when it is bound to the
        // very claim that is live now. A lost claim does not stand; a live
        // claim the record is not bound to does not stand until the record
        // is bound to it.
        helper attention_claim_stands(
            bound_at_utc_ms: u64,
            claimed_at_utc_ms: u64,
            lease_expires_at_utc_ms: u64,
            now_utc_ms: u64,
            claim_held_elsewhere: bool
        ) -> bool {
            (bound_at_utc_ms == 0
                && attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
                    == false
                && claimed_at_utc_ms == 0
                && claim_held_elsewhere == false)
                || (bound_at_utc_ms != 0
                    && attention_claim_live(
                        claimed_at_utc_ms,
                        lease_expires_at_utc_ms,
                        now_utc_ms
                    )
                    && bound_at_utc_ms == claimed_at_utc_ms)
        }

        // Whether the record of a binding that is being replaced owed a turn
        // nobody started: it was marked, or it stands at a revision the item
        // has moved past. Nothing is replaced when the record is "no
        // record". A replaced record that is started or unresolved is not
        // this helper's: the store's origin makes such a replacement begin
        // unresolved.
        helper attention_replaced_turn_owed(
            replaced_record: AttentionWeighingRecord,
            replaced_weighed_item_revision: u64,
            item_revision: u64
        ) -> bool {
            if replaced_record == AttentionWeighingRecord::NeverWeighed {
                true
            } else {
                (replaced_record == AttentionWeighingRecord::Baselined
                    || replaced_record == AttentionWeighingRecord::Weighed)
                    && replaced_weighed_item_revision < item_revision
            }
        }

        invariant live_has_no_terminal_time {
            (self.lifecycle_phase != Phase::Active && self.lifecycle_phase != Phase::Paused)
                || self.terminal_at_utc_ms == None
        }

        invariant paused_has_pause_state {
            self.lifecycle_phase == Phase::Paused || self.paused_until_utc_ms == None
        }

        invariant superseded_records_successor {
            self.lifecycle_phase != Phase::Superseded || self.superseded_by_binding_key != None
        }

        invariant unrecorded_carries_no_revision {
            (self.weighing_record != AttentionWeighingRecord::NoRecord
                && self.weighing_record != AttentionWeighingRecord::NeverWeighed
                && self.weighing_record != AttentionWeighingRecord::Unresolved)
                || self.weighed_item_revision == 0
        }

        invariant unrecorded_is_unbound {
            (self.weighing_record != AttentionWeighingRecord::NoRecord
                && self.weighing_record != AttentionWeighingRecord::Unresolved)
                || (self.bound_claimed_at_utc_ms == 0 && self.weighing_starts == 0)
        }

        invariant no_start_counted_means_no_start_claim {
            self.weighing_starts != 0 || self.started_claimed_at_utc_ms == 0
        }

        invariant incomplete_end_names_a_counted_start {
            self.incomplete_end_starts <= self.weighing_starts
        }

        invariant ended_incomplete_carries_its_marker {
            self.weighing_record != AttentionWeighingRecord::EndedIncomplete
                || self.incomplete_end_starts != 0
        }

        invariant anothers_write_is_marked_only_past_a_start {
            self.marked_item_revision == 0
                || (self.weighing_record == AttentionWeighingRecord::Started
                    && (self.marked_item_revision > self.weighed_item_revision
                        || self.started_over_record != AttentionWeighingRecord::NoRecord))
                || (self.marked_item_revision > self.weighed_item_revision
                    && (self.weighing_record == AttentionWeighingRecord::EndedIncomplete
                        || self.weighing_record == AttentionWeighingRecord::Baselined
                        || self.weighing_record == AttentionWeighingRecord::Weighed))
        }

        invariant only_a_start_under_the_marker_remembers_what_it_was_made_over {
            (self.started_over_record == AttentionWeighingRecord::NoRecord
                && self.started_over_item_revision == 0)
                || (self.weighing_record == AttentionWeighingRecord::Started
                    && self.incomplete_end_starts != 0)
        }

        invariant a_start_under_the_marker_remembers_what_it_was_made_over {
            self.weighing_record != AttentionWeighingRecord::Started
                || self.incomplete_end_starts == 0
                || self.started_over_record != AttentionWeighingRecord::NoRecord
        }

        invariant own_writes_are_recorded_only_past_a_standing_start {
            self.own_writes_through_item_revision == 0
                || (self.weighing_record == AttentionWeighingRecord::Started
                    && self.own_writes_through_item_revision > self.weighed_item_revision)
        }

        invariant anothers_mark_past_a_start_is_past_the_turns_own_writes {
            self.own_writes_through_item_revision == 0
                || self.marked_item_revision <= self.weighed_item_revision
                || self.marked_item_revision > self.own_writes_through_item_revision
        }

        disposition AttentionPaused => local seam NoOwnerRealization,
        disposition AttentionResumed => local seam NoOwnerRealization,
        disposition AttentionSuperseded => local seam NoOwnerRealization,
        disposition AttentionStopped => local seam NoOwnerRealization,
        disposition AttentionEligibilityClassified => local seam SurfaceResultAlignment,
        disposition AttentionAuthorityClassified => local seam SurfaceResultAlignment,
        disposition AttentionWeighingClassified => local seam SurfaceResultAlignment,
        disposition AttentionWeighingRecorded => local seam NoOwnerRealization,
        disposition AttentionClaimBound => local seam NoOwnerRealization,
        disposition AttentionWeighingReconciled => local seam NoOwnerRealization,
        disposition AttentionAttemptClassified => local seam SurfaceResultAlignment,
        disposition AttentionContinuityObserved => local seam SurfaceResultAlignment,
        disposition AttentionAnothersWriteMarked => local seam NoOwnerRealization,
        disposition AttentionIncompleteEndAcknowledged => local seam NoOwnerRealization,
        disposition AttentionIncompleteEndAcknowledgmentDeferred => local seam SurfaceResultAlignment,

        transition PauseActive {
            on input Pause { expected_revision, until_utc_ms }
            guard { self.lifecycle_phase == Phase::Active && self.revision == expected_revision }
            update {
                self.paused_until_utc_ms = until_utc_ms;
                self.revision += 1;
            }
            to Paused
            emit AttentionPaused { revision: self.revision }
        }

        transition PausePaused {
            on input Pause { expected_revision, until_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused && self.revision == expected_revision }
            update {
                self.paused_until_utc_ms = until_utc_ms;
                self.revision += 1;
            }
            to Paused
            emit AttentionPaused { revision: self.revision }
        }

        transition ResumePaused {
            on input Resume { expected_revision }
            guard { self.lifecycle_phase == Phase::Paused && self.revision == expected_revision }
            update {
                self.paused_until_utc_ms = None;
                self.revision += 1;
            }
            to Active
            emit AttentionResumed { revision: self.revision }
        }

        transition SupersedeActive {
            on input Supersede { expected_revision, superseded_by_binding_key, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active && self.revision == expected_revision }
            update {
                self.paused_until_utc_ms = None;
                self.superseded_by_binding_key = Some(superseded_by_binding_key);
                self.terminal_at_utc_ms = Some(at_utc_ms);
                self.revision += 1;
            }
            to Superseded
            emit AttentionSuperseded { revision: self.revision }
        }

        transition SupersedePaused {
            on input Supersede { expected_revision, superseded_by_binding_key, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused && self.revision == expected_revision }
            update {
                self.paused_until_utc_ms = None;
                self.superseded_by_binding_key = Some(superseded_by_binding_key);
                self.terminal_at_utc_ms = Some(at_utc_ms);
                self.revision += 1;
            }
            to Superseded
            emit AttentionSuperseded { revision: self.revision }
        }

        transition StopActive {
            on input Stop { expected_revision, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Active && self.revision == expected_revision }
            update {
                self.paused_until_utc_ms = None;
                self.terminal_at_utc_ms = Some(at_utc_ms);
                self.revision += 1;
            }
            to Stopped
            emit AttentionStopped { revision: self.revision }
        }

        transition StopPaused {
            on input Stop { expected_revision, at_utc_ms }
            guard { self.lifecycle_phase == Phase::Paused && self.revision == expected_revision }
            update {
                self.paused_until_utc_ms = None;
                self.terminal_at_utc_ms = Some(at_utc_ms);
                self.revision += 1;
            }
            to Stopped
            emit AttentionStopped { revision: self.revision }
        }

        // --- Attention-projection eligibility classification ---
        //
        // The eligibility verdict over the machine-owned lifecycle_phase +
        // paused_until_utc_ms is a machine fact. The shell extracts only the raw
        // wall-clock `now_utc_ms`; the transitions below own the eligibility
        // POLICY and each self-loop in their phase (classification never mutates
        // lifecycle state), emitting exactly one `eligible` verdict. The Paused
        // arms own the deadline-elapsed rule (`paused_until <= now`) the shell
        // used to re-derive.

        transition ClassifyEligibilityActive {
            on input ClassifyAttentionEligibility { now_utc_ms }
            guard "active_is_eligible" { self.lifecycle_phase == Phase::Active }
            update {}
            to Active
            emit AttentionEligibilityClassified { eligible: true }
        }

        transition ClassifyEligibilityPausedElapsed {
            on input ClassifyAttentionEligibility { now_utc_ms }
            guard "paused" { self.lifecycle_phase == Phase::Paused }
            guard "deadline_elapsed" {
                self.paused_until_utc_ms != None
                    && self.paused_until_utc_ms.get("value") <= now_utc_ms
            }
            update {}
            to Paused
            emit AttentionEligibilityClassified { eligible: true }
        }

        transition ClassifyEligibilityPausedPending {
            on input ClassifyAttentionEligibility { now_utc_ms }
            guard "paused" { self.lifecycle_phase == Phase::Paused }
            guard "deadline_not_elapsed" {
                self.paused_until_utc_ms == None
                    || self.paused_until_utc_ms.get("value") > now_utc_ms
            }
            update {}
            to Paused
            emit AttentionEligibilityClassified { eligible: false }
        }

        transition ClassifyEligibilitySuperseded {
            on input ClassifyAttentionEligibility { now_utc_ms }
            guard "superseded_is_ineligible" { self.lifecycle_phase == Phase::Superseded }
            update {}
            to Superseded
            emit AttentionEligibilityClassified { eligible: false }
        }

        transition ClassifyEligibilityStopped {
            on input ClassifyAttentionEligibility { now_utc_ms }
            guard "stopped_is_ineligible" { self.lifecycle_phase == Phase::Stopped }
            update {}
            to Stopped
            emit AttentionEligibilityClassified { eligible: false }
        }

        // --- Projected-authority permission classification ---
        //
        // The per-stance tool-admission capability bits are a machine fact
        // derived purely from the raw binding facts `(mode, delegated_authority)`.
        // This is the complete mode->capability truth table the attention-scoped
        // tool surface mirrors: the shell is a pure tool-name -> capability-bit
        // decoder over these bits, holding no per-mode allow-set of its own. The
        // policy is lifecycle-phase independent, so this self-loops in every
        // phase; it never mutates lifecycle state.
        transition ClassifyAuthority {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ClassifyAttentionAuthority { mode, delegated_authority }
            update {}
            to Active
            emit AttentionAuthorityClassified {
                can_get: attention_can_get(mode),
                can_add_evidence: attention_can_add_evidence(mode),
                can_release: attention_can_release(mode),
                can_update: attention_can_update(mode),
                can_block: attention_can_block(mode),
                can_create: attention_can_create(mode),
                can_link: attention_can_link(mode),
                can_link_parent: attention_can_link_parent(mode),
                can_link_related: attention_can_link_related(mode),
                can_link_derived_from: attention_can_link_derived_from(mode),
                can_close_own_review_item: attention_can_close_own_review_item(mode, delegated_authority),
                can_close_if_policy_allows: attention_can_close_if_policy_allows(mode, delegated_authority)
            }
        }

        // --- Attention weighing: is a turn owed, and may it start ---
        //
        // The verdict over the weighing record, the item's revision and the
        // claim observation is a machine fact. Classification never mutates
        // state. Exactly one of the thirteen arms below and the two for a
        // record whose start ended incomplete (further down) is enabled in every
        // state for every argument, in this order: a binding that is not
        // Active is NotActive; an Active one whose host has not opted in to
        // starting turns is OptedOut; one whose ledger the host's witness
        // does not carry is ContinuityNotCarried; one with no record is
        // NoRecord; a
        // record the store's evidence does not carry is Untrusted; a trusted
        // record that is unresolved is Unresolved; otherwise a record whose
        // claim is lost (its own claim gone, the target's claim lapsed, or
        // another owner's claim on the item) is ClaimLost and a live claim
        // the record is not bound to is ClaimChanged, except that a record
        // at "started" takes no bind and is Started under any claim that is
        // not lost; otherwise the claim stands and the record decides.

        // The host's switch. Starting attention turns is opt-in: while the
        // host has not opted in, an Active binding answers "opted out"
        // whatever its record says, no claim is bound and the start has no
        // arm. Marks, completions and reconciliations do not ask the switch:
        // what is owed is still recorded, and a turn that was started before
        // the switch was turned off still completes.
        transition ClassifyWeighingOptedOut {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_not_enabled" { turn_starts_enabled == false }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::OptedOut }
        }

        // The host's continuity witness. A ledger cannot tell, from inside the
        // state it lives in, an ordinary restart from a copy of that whole
        // state put back: both read the same. The witness is kept by the
        // host outside that state, and it carries the ledger only when it
        // names this ledger, is of the ledger's epoch and counts as many
        // committed starts and as many committed resolutions (completions,
        // withdrawals, reconciliations) as the ledger does. Absent,
        // unreadable, another ledger's, of another epoch, ahead or behind
        // in either count: continuity is not carried, the binding answers so whatever its record says, no claim
        // is bound and the start has no arm. Marks, completions, withdrawals
        // and reconciliations do not ask it.
        transition ClassifyWeighingContinuityNotCarried {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_not_carried" { continuity_carried == false }
            update {}
            to Active
            emit AttentionWeighingClassified {
                verdict: AttentionWeighingVerdict::ContinuityNotCarried
            }
        }

        transition ClassifyWeighingNoRecord {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "no_record" { self.weighing_record == AttentionWeighingRecord::NoRecord }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::NoRecord }
        }

        // A record the store's evidence does not carry: of another epoch than
        // the ledger's, naming another item or target than its binding's, or
        // standing at a revision ahead of the item's. It is weighed by
        // nothing, whatever it says.
        transition ClassifyWeighingUntrusted {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "has_record" { self.weighing_record != AttentionWeighingRecord::NoRecord }
            guard "record_not_trusted" {
                record_epoch != ledger_epoch
                    || record_names_binding == false
                    || item_revision < self.weighed_item_revision
            }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::Untrusted }
        }

        // An earlier start was left behind when this binding was created:
        // nothing is owed, whatever the claim and the item's revision are.
        transition ClassifyWeighingUnresolved {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "unresolved" {
                self.weighing_record == AttentionWeighingRecord::Unresolved
            }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::Unresolved }
        }

        transition ClassifyWeighingClaimLost {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "has_record" { self.weighing_record != AttentionWeighingRecord::NoRecord }
            guard "not_unresolved" {
                self.weighing_record != AttentionWeighingRecord::Unresolved
            }
            guard "claim_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                ) == false
            }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::ClaimLost }
        }

        // A live claim the record is not bound to: a record never bound, or
        // one bound to an earlier claim. Not for a record at "started": a
        // start keeps the claim it was made under, so such a record takes no
        // bind and is "started" under any claim that is not lost.
        transition ClassifyWeighingClaimChanged {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "has_record" { self.weighing_record != AttentionWeighingRecord::NoRecord }
            guard "not_unresolved" {
                self.weighing_record != AttentionWeighingRecord::Unresolved
            }
            guard "no_start_outstanding" {
                self.weighing_record != AttentionWeighingRecord::Started
            }
            // Implied by "claim_live"; stated so that this arm and the lost
            // claim's arm carry the same test and its negation.
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "claim_live" {
                attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "bound_to_another_claim" {
                self.bound_claimed_at_utc_ms != claimed_at_utc_ms
            }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::ClaimChanged }
        }

        transition ClassifyWeighingNeverWeighed {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "never_weighed" {
                self.weighing_record == AttentionWeighingRecord::NeverWeighed
            }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::Owed }
        }

        transition ClassifyWeighingStartedBehind {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "item_moved_since_the_start" { self.weighed_item_revision < item_revision }
            update {}
            to Active
            // A start is outstanding, whether or not the item has moved
            // since: a write during a turn starts no second one.
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::Started }
        }

        // Never UpToDate: the machine cannot know whether the started turn
        // still runs or was cut.
        transition ClassifyWeighingStartedCurrent {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "started_at_the_item_revision" { self.weighed_item_revision >= item_revision }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::Started }
        }

        transition ClassifyWeighingBehind {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "stands_at_a_revision" {
                self.weighing_record == AttentionWeighingRecord::Baselined
                    || self.weighing_record == AttentionWeighingRecord::Weighed
            }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "item_moved_since_the_weighing" { self.weighed_item_revision < item_revision }
            guard "no_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts == 0 }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::Owed }
        }

        transition ClassifyWeighingCurrent {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "stands_at_a_revision" {
                self.weighing_record == AttentionWeighingRecord::Baselined
                    || self.weighing_record == AttentionWeighingRecord::Weighed
            }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "weighed_at_the_item_revision" { self.weighed_item_revision >= item_revision }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::UpToDate }
        }

        transition ClassifyWeighingNotActive {
            per_phase [Paused, Superseded, Stopped]
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            update {}
            to Paused
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::NotActive }
        }

        // Whether the ledger is carried: the store is level with the ledger's
        // record of it AND the host's continuity witness carries the ledger.
        // Exactly one of the three arms below is enabled for every argument,
        // in every phase. The witness is compared first: where it does not
        // carry the ledger the second arm answers, whatever the store
        // reads, as before; where it carries the ledger the first and the
        // third split on the store (not level: a writer that knows no
        // ledger wrote it, or the head holds no record of the store's
        // sequence). The comparisons are made here and nowhere else:
        // the other inputs take this answer, so the values are compared once
        // per act and not drawn again with every act's own values.
        transition ObserveContinuityCarried {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ObserveAttentionContinuity {
                witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts,
                witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence
            }
            guard "continuity_carried" {
                attention_continuity_carried(
                    witness_names_ledger,
                    witness_epoch,
                    ledger_epoch,
                    witness_starts,
                    ledger_starts,
                    witness_resolutions,
                    ledger_resolutions
                )
            }
            guard "store_level" {
                attention_store_level(ledger_store_seen, store_sequence)
            }
            update {}
            to Active
            emit AttentionContinuityObserved {
                carried: true,
                cause: AttentionContinuityCause::Carried
            }
        }

        transition ObserveContinuityNotCarried {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ObserveAttentionContinuity {
                witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts,
                witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence
            }
            guard "continuity_not_carried" {
                attention_continuity_carried(
                    witness_names_ledger,
                    witness_epoch,
                    ledger_epoch,
                    witness_starts,
                    ledger_starts,
                    witness_resolutions,
                    ledger_resolutions
                ) == false
            }
            update {}
            to Active
            emit AttentionContinuityObserved {
                carried: false,
                cause: AttentionContinuityCause::NotCarriedByTheWitness
            }
        }

        // The witness carries the ledger and the store is not level with
        // the ledger's record of it. Nothing is carried, and the answer says
        // why, so that a host and an operator read which of the two closed
        // the ledger. It updates nothing.
        transition ObserveContinuityStoreWrittenPast {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ObserveAttentionContinuity {
                witness_names_ledger, witness_epoch, ledger_epoch, witness_starts, ledger_starts,
                witness_resolutions, ledger_resolutions, ledger_store_seen, store_sequence
            }
            guard "continuity_carried" {
                attention_continuity_carried(
                    witness_names_ledger,
                    witness_epoch,
                    ledger_epoch,
                    witness_starts,
                    ledger_starts,
                    witness_resolutions,
                    ledger_resolutions
                )
            }
            guard "store_not_level" {
                attention_store_level(ledger_store_seen, store_sequence) == false
            }
            update {}
            to Active
            emit AttentionContinuityObserved {
                carried: false,
                cause: AttentionContinuityCause::StoreWrittenPast
            }
        }

        // The attempt classification: whether one attempt is still the
        // binding's outstanding start, and whether it may be handed over
        // again. It writes nothing and records no start. Exactly one of the
        // nine arms below and the one for a record whose start ended
        // incomplete (further down) is enabled in every state for every argument, in
        // this order: a binding that is not Active, a host that has not
        // opted in, a ledger the witness does not carry and a record the
        // ledger's evidence does not carry all answer "closed": nothing is
        // said about the attempt. A carried record that is not started at
        // the attempt's count answers "not this attempt": the attempt is
        // over. Then the attempt stands. Handing it over again may be the
        // turn's real start, when the first hand-over never arrived, so it
        // is never done beside a lost claim: when the record's claim is
        // lost as the weighing classification reads it (the target's lease
        // ended, the target released a claim the record was bound to,
        // another owner holds the item) the answer is "claim lost". A
        // target that holds a live claim of its own, taken before or after
        // the start, has not lost it. A start that was
        // recorded may have been handed
        // over already, and nothing in the record says whether it arrived:
        // the same attempt is handed over again only to the target the
        // start was recorded for, and only when the caller states a
        // de-duplication that holds for that target. Without the statement
        // the answer is "do not resubmit"; for another target it is
        // "another target"; either way the record stays started and waits
        // for its end or its reconciliation.
        transition ClassifyAttemptOptedOut {
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_not_enabled" { turn_starts_enabled == false }
            update {}
            to Active
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::Closed
            }
        }

        transition ClassifyAttemptContinuityNotCarried {
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_not_carried" { continuity_carried == false }
            update {}
            to Active
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::Closed
            }
        }

        transition ClassifyAttemptUntrusted {
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_not_trusted" {
                record_epoch != ledger_epoch
                    || record_names_binding == false
                    || item_revision < self.weighed_item_revision
            }
            update {}
            to Active
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::Closed
            }
        }

        transition ClassifyAttemptNotTheStandingStart {
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "not_started_at_the_attempts_count" {
                self.weighing_record != AttentionWeighingRecord::Started
                    || self.weighing_starts != attempt_starts
            }
            guard "no_incomplete_end_stands" {
                self.weighing_record != AttentionWeighingRecord::EndedIncomplete
            }
            update {}
            to Active
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::NotThisAttempt
            }
        }

        transition ClassifyAttemptClaimLost {
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "at_the_attempts_count" { self.weighing_starts == attempt_starts }
            guard "claim_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                ) == false
            }
            update {}
            to Active
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::ClaimLost
            }
        }

        transition ClassifyAttemptAnotherTarget {
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "at_the_attempts_count" { self.weighing_starts == attempt_starts }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "another_target" { handover_target_is_recorded == false }
            update {}
            to Active
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::AnotherTarget
            }
        }

        transition ClassifyAttemptDoNotResubmit {
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "at_the_attempts_count" { self.weighing_starts == attempt_starts }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "the_recorded_target" { handover_target_is_recorded == true }
            guard "no_deduplication_stated" {
                deduplication == AttentionHandoverDeduplication::NotStated
            }
            update {}
            to Active
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::DoNotResubmit
            }
        }

        transition ClassifyAttemptHandOverAgain {
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "at_the_attempts_count" { self.weighing_starts == attempt_starts }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "the_recorded_target" { handover_target_is_recorded == true }
            guard "deduplication_stated" {
                deduplication == AttentionHandoverDeduplication::DurableForTheTarget
            }
            update {}
            to Active
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::HandOverAgain
            }
        }

        transition ClassifyAttemptNotActive {
            per_phase [Paused, Superseded, Stopped]
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            update {}
            to Paused
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::Closed
            }
        }

        // The first record. It is written from "no record" only, so a binding
        // gets it once, and only the store sends it, inside the transaction
        // that creates the binding. With nothing unresolved before it the
        // record is baselined at the item's revision: being bound owes no
        // turn; a turn is owed once the item moves and is marked.
        transition InitializeWeighingAtCreation {
            on input InitializeAttentionWeighing {
                origin,
                item_revision,
                creator,
                mode,
                replaced_record,
                replaced_weighed_item_revision
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "no_record" { self.weighing_record == AttentionWeighingRecord::NoRecord }
            guard "nothing_unresolved_before_it" {
                origin == AttentionWeighingOrigin::BindingCreated
            }
            guard "baselines_a_real_revision" { item_revision > 0 }
            guard "the_creation_owes_nothing" {
                creator != AttentionBindingCreator::AnotherThanTheTarget
                    || mode != WorkAttentionMode::Pursue
            }
            guard "an_unstated_creation_replaces_no_owed_work" {
                creator != AttentionBindingCreator::NotStated
                    || attention_replaced_turn_owed(
                        replaced_record,
                        replaced_weighed_item_revision,
                        item_revision
                    ) == false
            }
            update {
                self.weighing_record = AttentionWeighingRecord::Baselined;
                self.weighed_item_revision = item_revision;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Baselined,
                item_revision: item_revision
            }
        }

        // The first record of a new binding that pursues its item and was
        // made by another than its target (a host hands an idle member a
        // goal): never weighed, so a turn is owed for the item as it stands
        // and starts with no second write. It is taken only where the
        // baselined record would be: an Active binding with no record and
        // nothing unresolved before it. A binding its own target makes and
        // a binding in another mode are baselined above; so is a creation
        // that did not say who made it, unless it replaces owed work (the
        // arm below). The record carries no revision, is bound
        // to no claim and counts no start; whether the turn then starts is
        // the start's own question (the host's switch, continuity, the
        // claim).
        transition InitializeWeighingOwed {
            on input InitializeAttentionWeighing {
                origin,
                item_revision,
                creator,
                mode,
                replaced_record,
                replaced_weighed_item_revision
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "no_record" { self.weighing_record == AttentionWeighingRecord::NoRecord }
            guard "nothing_unresolved_before_it" {
                origin == AttentionWeighingOrigin::BindingCreated
            }
            guard "owes_at_a_real_revision" { item_revision > 0 }
            guard "made_by_another_than_its_target" {
                creator == AttentionBindingCreator::AnotherThanTheTarget
            }
            guard "pursues" { mode == WorkAttentionMode::Pursue }
            update {
                self.weighing_record = AttentionWeighingRecord::NeverWeighed;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::NeverWeighed,
                item_revision: 0
            }
        }

        // The first record of a replacement made by an act that does not
        // say who made it, in place of a binding that was positively owed a
        // turn nobody started (its record was marked, or stood behind the
        // item's revision): unresolved. Preserving a predecessor's owed
        // work is consistent only with an authenticated creation and all
        // normal start gates: a pursuing replacement made by another than
        // its target owes its first turn by the arm above, whatever was
        // replaced. A replacement its own target makes is baselined: the
        // target acts in its own turn on the item as it stands and owes
        // itself no further start. A replacement nobody can authenticate
        // neither starts the owed work nor clears it: its record is closed
        // and on record, and only a reconciliation opens it. The
        // reconciliation leaves the record baselined at the item's
        // revision: that attributed act of an operator, and nothing else,
        // is what clears the owed turn; a later write of the item owes a
        // turn again, by the ordinary rule. That a turn
        // was owed is read from the replaced binding's own trusted row and
        // never inferred from a missing one: a replaced binding with no
        // row, an untrusted row or a start outstanding makes the store's
        // origin say so, and the arm below answers.
        transition InitializeWeighingUnresolvedOverOwedWork {
            on input InitializeAttentionWeighing {
                origin,
                item_revision,
                creator,
                mode,
                replaced_record,
                replaced_weighed_item_revision
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "no_record" { self.weighing_record == AttentionWeighingRecord::NoRecord }
            guard "nothing_unresolved_before_it" {
                origin == AttentionWeighingOrigin::BindingCreated
            }
            guard "names_a_real_revision" { item_revision > 0 }
            guard "the_creating_act_does_not_say_who_made_it" {
                creator == AttentionBindingCreator::NotStated
            }
            guard "it_replaces_owed_work" {
                attention_replaced_turn_owed(
                    replaced_record,
                    replaced_weighed_item_revision,
                    item_revision
                )
            }
            update {
                self.weighing_record = AttentionWeighingRecord::Unresolved;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Unresolved,
                item_revision: 0
            }
        }

        // The first record of a binding created while an earlier binding it
        // concerns stands at a start with no completion, has no record or has
        // a record the store does not trust: unresolved. It carries no
        // revision, is bound to no claim and counts no start.
        transition InitializeWeighingUnresolved {
            on input InitializeAttentionWeighing {
                origin,
                item_revision,
                creator,
                mode,
                replaced_record,
                replaced_weighed_item_revision
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "no_record" { self.weighing_record == AttentionWeighingRecord::NoRecord }
            guard "an_earlier_start_is_unresolved" {
                origin == AttentionWeighingOrigin::EarlierStartUnresolved
            }
            guard "names_a_real_revision" { item_revision > 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::Unresolved;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Unresolved,
                item_revision: 0
            }
        }

        // The same first record for a binding that is not Active. A binding
        // that was paused, replaced or stopped before the ledger existed is
        // given an unresolved record, never a baselined one. Only the
        // adoption of bindings older than the ledger sends it: a binding
        // created with the ledger is Active when its record is written.
        transition InitializeWeighingUnresolvedNotActive {
            per_phase [Paused, Superseded, Stopped]
            on input InitializeAttentionWeighing {
                origin,
                item_revision,
                creator,
                mode,
                replaced_record,
                replaced_weighed_item_revision
            }
            guard "no_record" { self.weighing_record == AttentionWeighingRecord::NoRecord }
            guard "an_earlier_start_is_unresolved" {
                origin == AttentionWeighingOrigin::EarlierStartUnresolved
            }
            guard "names_a_real_revision" { item_revision > 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::Unresolved;
                self.own_writes_through_item_revision = 0;
            }
            to Paused
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Unresolved,
                item_revision: 0
            }
        }

        // The unweighed mark takes a record that exists back to never
        // weighed; it brings no record into being: on "no record" it is
        // refused. Under a live claim it binds the record to that claim; with
        // no live claim it writes no claim, so a record already bound keeps
        // the claim it was bound to. It carries no actor and no reason, so it
        // reopens nothing: a record at "started" leaves only by the
        // completion or the withdrawal of that start or by a
        // reconciliation, and a record
        // baselined or weighed is
        // marked only once the item has moved past the revision it stands at.
        // On a record at "started" and on a record whose start ended
        // incomplete the mark has arms of its own (further down): they keep
        // the record's state and store the marked revision. While an
        // incomplete end stands unacknowledged the unweighed mark is not
        // taken at all: a record that stands at a revision then has a
        // mark arm of its own as well.
        transition ReconsiderReleasedDependency {
            on input ObserveDependencyReady {
                expected_revision, item_revision, record_epoch, ledger_epoch,
                record_names_binding, continuity_carried, turn_starts_enabled,
                pursues, still_ready, latest_sequence, covered_sequence, started_sequence
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "revision_current" { self.revision == expected_revision }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "pursuing" { pursues == true }
            guard "dependency_still_released" { still_ready == true }
            guard "new_close" { latest_sequence > covered_sequence }
            guard "no_start_outstanding" { started_sequence == 0 }
            guard "settled_record" {
                self.weighing_record == AttentionWeighingRecord::Weighed
                    || self.weighing_record == AttentionWeighingRecord::Baselined
            }
            guard "same_revision" { self.weighed_item_revision == item_revision }
            guard "no_unresolved_end" { self.incomplete_end_starts == 0 }
            guard "no_unweighed_write" { self.marked_item_revision == 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::NeverWeighed;
                self.weighed_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::NeverWeighed,
                item_revision: 0
            }
        }

        transition RestoreReleasedDependency {
            per_phase [Active, Paused, Superseded, Stopped]
            on input RestoreUnadmittedDependency {
                started_revision, recorded_own_revision, observed_item_revision, starts, prior,
                captured_sequence, covered_sequence, latest_sequence,
                record_epoch, ledger_epoch, record_names_binding, continuity_carried
            }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "after_withdrawal" { self.weighing_record == AttentionWeighingRecord::NeverWeighed }
            guard "same_attempt" { self.weighing_starts == starts && starts > 0 }
            guard "settled_before_start" {
                prior == AttentionWeighingRecord::Weighed || prior == AttentionWeighingRecord::Baselined
            }
            guard "real_revision" { started_revision > 0 }
            guard "not_ahead_of_item" { started_revision <= observed_item_revision }
            guard "own_writes_follow_start" {
                recorded_own_revision == 0 || recorded_own_revision > started_revision
            }
            guard "own_writes_not_ahead_of_item" { recorded_own_revision <= observed_item_revision }
            guard "uncovered_at_start" { captured_sequence > covered_sequence }
            guard "captured_in_ledger" { captured_sequence <= latest_sequence }
            guard "no_unresolved_end" { self.incomplete_end_starts == 0 }
            guard "no_unweighed_write" { self.marked_item_revision == 0 }
            update {
                self.weighing_record = prior;
                if recorded_own_revision == 0 {
                    self.weighed_item_revision = started_revision;
                } else {
                    self.weighed_item_revision = recorded_own_revision;
                }
            }
            to Active
            emit AttentionWeighingRecorded { record: prior, item_revision: self.weighed_item_revision }
        }

        transition MarkUnweighedClaimed {
            on input MarkAttentionUnweighed {
                expected_revision,
                item_revision,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                written_by,
                writer_is_the_bindings_target
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "has_record" { self.weighing_record != AttentionWeighingRecord::NoRecord }
            guard "not_unresolved" {
                self.weighing_record != AttentionWeighingRecord::Unresolved
            }
            guard "claim_live" {
                attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "no_start_outstanding" {
                self.weighing_record != AttentionWeighingRecord::Started
            }
            guard "no_incomplete_end_stands" {
                self.weighing_record != AttentionWeighingRecord::EndedIncomplete
            }
            guard "reopens_nothing_at_an_unchanged_revision" {
                (self.weighing_record != AttentionWeighingRecord::Baselined
                    && self.weighing_record != AttentionWeighingRecord::Weighed)
                    || item_revision > self.weighed_item_revision
            }
            guard "no_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts == 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::NeverWeighed;
                self.weighed_item_revision = 0;
                self.bound_claimed_at_utc_ms = claimed_at_utc_ms;
                self.marked_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::NeverWeighed,
                item_revision: 0
            }
        }

        transition MarkUnweighedUnclaimed {
            on input MarkAttentionUnweighed {
                expected_revision,
                item_revision,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                written_by,
                writer_is_the_bindings_target
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "has_record" { self.weighing_record != AttentionWeighingRecord::NoRecord }
            guard "not_unresolved" {
                self.weighing_record != AttentionWeighingRecord::Unresolved
            }
            guard "claim_absent" {
                attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
                    == false
            }
            guard "no_start_outstanding" {
                self.weighing_record != AttentionWeighingRecord::Started
            }
            guard "no_incomplete_end_stands" {
                self.weighing_record != AttentionWeighingRecord::EndedIncomplete
            }
            guard "reopens_nothing_at_an_unchanged_revision" {
                (self.weighing_record != AttentionWeighingRecord::Baselined
                    && self.weighing_record != AttentionWeighingRecord::Weighed)
                    || item_revision > self.weighed_item_revision
            }
            guard "no_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts == 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::NeverWeighed;
                self.weighed_item_revision = 0;
                self.marked_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::NeverWeighed,
                item_revision: 0
            }
        }

        // The arm that binds and re-binds (`BindClaimActive`, below the two
        // arms of the writer's own write): a live claim in the target's own
        // key that the record is not bound to. It writes the claim and
        // nothing else, so what was owed stays owed.
        //
        // The write of the binding's own target, weighed for nobody: the
        // record moves to the revision the write left the item at, and
        // nothing else changes. It is taken only on a record that stands
        // at a revision (baselined or weighed) and only when the chain is
        // unbroken: the record stands at exactly the revision before the
        // write, so a write by anybody else in between is never passed
        // over, and the write is not past the item. Those two bounds also
        // refuse a record ahead of its item. A record at "started" has an
        // arm of its own, appended last (`WeighPursuerWriteStarted`): it
        // keeps the record where it stands and stores the written revision
        // in a member of its own. A marked record takes none: its turn is
        // owed. It asks no claim and no continuity, like a mark: it starts
        // nothing and raises no count. It is taken while the binding is
        // paused as well: a pause governs starts, not what the target's
        // own write owes.
        transition WeighPursuerWriteBaselined {
            per_phase [Active, Paused]
            on input WeighAttentionPursuerWrite {
                expected_revision,
                item_revision,
                written_item_revision,
                record_epoch,
                ledger_epoch,
                record_names_binding
            }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "revision_current" { self.revision == expected_revision }
            guard "baselined" { self.weighing_record == AttentionWeighingRecord::Baselined }
            guard "the_write_is_not_past_the_item" { written_item_revision <= item_revision }
            guard "the_chain_is_unbroken" {
                written_item_revision == self.weighed_item_revision + 1
            }
            guard "no_write_by_another_is_marked" { self.marked_item_revision == 0 }
            update {
                self.weighed_item_revision = written_item_revision;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Baselined,
                item_revision: written_item_revision
            }
        }

        // The same for a record a turn has weighed.
        transition WeighPursuerWriteWeighed {
            per_phase [Active, Paused]
            on input WeighAttentionPursuerWrite {
                expected_revision,
                item_revision,
                written_item_revision,
                record_epoch,
                ledger_epoch,
                record_names_binding
            }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "revision_current" { self.revision == expected_revision }
            guard "weighed" { self.weighing_record == AttentionWeighingRecord::Weighed }
            guard "the_write_is_not_past_the_item" { written_item_revision <= item_revision }
            guard "the_chain_is_unbroken" {
                written_item_revision == self.weighed_item_revision + 1
            }
            guard "no_write_by_another_is_marked" { self.marked_item_revision == 0 }
            update {
                self.weighed_item_revision = written_item_revision;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Weighed,
                item_revision: written_item_revision
            }
        }

        transition BindClaimActive {
            on input BindAttentionClaim {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                continuity_carried, record_epoch, ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "has_record" { self.weighing_record != AttentionWeighingRecord::NoRecord }
            guard "not_unresolved" {
                self.weighing_record != AttentionWeighingRecord::Unresolved
            }
            guard "no_start_outstanding" {
                self.weighing_record != AttentionWeighingRecord::Started
            }
            guard "claim_live" {
                attention_claim_live(claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms)
            }
            guard "bound_to_another_claim" {
                self.bound_claimed_at_utc_ms != claimed_at_utc_ms
            }
            update {
                self.bound_claimed_at_utc_ms = claimed_at_utc_ms;
            }
            to Active
            emit AttentionClaimBound { claimed_at_utc_ms: claimed_at_utc_ms }
        }

        // The committed start of an attention turn: only while the record's
        // claim stands, only for the item's current revision, only when a
        // turn is owed, and only under the count the hand-over was offered
        // under. A count the record has passed has no arm: such an offer is
        // refused and starts nothing. A record at "started" is never owed,
        // at any revision and under any count: the machine itself refuses a
        // second start, whatever a caller asked first, and an attempt whose
        // completion never comes is not started again. While an incomplete
        // end stands unacknowledged this arm is never taken: a start is
        // then made only for a named mark, by the arms at the end.
        transition TurnStartFirst {
            on input RecordAttentionTurnStart {
                expected_revision,
                projected_item_revision,
                item_revision,
                offered_starts,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere,
                turn_starts_enabled,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                exchange_depth
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            // Members that pursue one item answer each other's writes. A
            // turn started for a write that was made inside another turn
            // is one link further down a chain. Four links are started;
            // the fifth is not, and the record stays owed as it is until a
            // write that is no link of the chain owes its turn. A turn
            // that stands in no chain has depth 0 and is never refused
            // here.
            guard "exchange_within_limit" { exchange_depth <= 4 }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "weighs_the_current_item" { projected_item_revision == item_revision }
            guard "weighs_a_real_revision" { item_revision > 0 }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "offer_is_current" { self.weighing_starts == offered_starts }
            guard "is_owed" {
                self.weighing_record == AttentionWeighingRecord::NeverWeighed
                    || ((self.weighing_record == AttentionWeighingRecord::Baselined
                        || self.weighing_record == AttentionWeighingRecord::Weighed)
                        && item_revision > self.weighed_item_revision)
            }
            guard "no_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts == 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::Started;
                self.weighed_item_revision = item_revision;
                self.weighing_starts += 1;
                self.started_claimed_at_utc_ms = self.bound_claimed_at_utc_ms;
                self.marked_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Started,
                item_revision: item_revision
            }
        }

        // The completion of a started turn: at the revision the record was
        // started at, and for exactly the start its offer made: the count is
        // the offer's plus one. A completion of an earlier start, or of a
        // start that was never made, completes nothing. It never moves the
        // count. It clears only what the store itself recorded: this arm is
        // the completion of a turn of which the store recorded no own
        // write and during which no write by another was marked past the
        // started revision. It leaves the record weighed at the started
        // revision, so a write made during the turn that the store could
        // not attribute still owes a turn, by the ordinary rule. What the
        // turn's caller says of how far the turn wrote is not read. A mark
        // at or below the started revision is the one a start under the
        // marker was made for, and the turn weighed it: it is cleared. It
        // is taken in every phase and asks no binding revision: a pause
        // governs starts, not whether a turn that ran has weighed its
        // revision, and a turn whose binding was paused or replaced while
        // it ran did end. The three other completions are further down: a
        // mark past the started revision is kept, in every regime
        // (`TurnCompletedKeepingAnothersMark`), and a turn whose own
        // writes the store recorded is weighed at the last of them (the
        // two arms appended last).
        transition TurnCompleted {
            per_phase [Active, Paused, Superseded, Stopped]
            on input RecordAttentionTurnCompleted {
                item_revision,
                offered_starts,
                observed_item_revision,
                weighed_through_item_revision,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "completes_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "completes_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "the_store_recorded_no_write_of_the_turn" {
                self.own_writes_through_item_revision == 0
            }
            guard "no_write_by_another_is_marked_past_the_started_revision" {
                self.marked_item_revision <= self.weighed_item_revision
            }
            update {
                self.weighing_record = AttentionWeighingRecord::Weighed;
                self.weighed_item_revision = item_revision;
                self.marked_item_revision = 0;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Weighed,
                item_revision: item_revision
            }
        }

        // The withdrawal of a start whose hand-over was refused: the record
        // goes back to never weighed, so the turn is owed again, and a later
        // start is made under the next count: the withdrawn start's count is
        // spent. Only that very start is withdrawn: the record must stand at
        // "started" at the named revision with the count the offer's plus
        // one. It is taken in every phase, as the completion is. A start
        // made while an incomplete end stands unacknowledged is withdrawn
        // by arms of its own, at the end: under the marker nothing is
        // owed without a named mark, so the record is put back where it
        // stood and never left "never weighed".
        transition WithdrawTurnStart {
            per_phase [Active, Paused, Superseded, Stopped]
            on input WithdrawAttentionTurnStart {
                item_revision,
                offered_starts,
                observed_item_revision,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "withdraws_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "withdraws_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "no_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts == 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::NeverWeighed;
                self.weighed_item_revision = 0;
                self.marked_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::NeverWeighed,
                item_revision: 0
            }
        }

        // The reconciliation: the only way out of "unresolved" and, beside
        // the completion and the withdrawal of that very start, the only way
        // out of "started".
        // It is taken in every phase: the record of a binding that was
        // replaced or stopped still stands in the ledger, and the next
        // binding of its item begins unresolved until that record is
        // reconciled. It needs the host's grant, the item's revision as its
        // fence and the count of the attempt it names, and a row that names
        // this binding. It also takes a record of an older ledger epoch and
        // a record ahead of its item, whatever their value: after a declared
        // restore every earlier row is of an older epoch, and this is the
        // one act that carries a row into the current one. A row that names
        // another binding is never taken. The record is left baselined at the
        // item's revision: nothing is owed for that revision, so the attempt
        // is not started again, and a turn is owed only once the item has
        // moved and is marked. The count is kept: a completion of the
        // reconciled start, arriving late, finds no record at "started" and
        // completes nothing, and a later start is made under the next count.
        // It also takes a record whose start ended incomplete, named
        // singly as a standing start is, and clears a mark of another's
        // write with what was owed. It never clears the marker of an
        // incomplete end: that takes the operator's own word, and the two
        // acknowledging arms further down.
        transition ReconcileWeighing {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ReconcileAttentionWeighing {
                expected_revision,
                item_revision,
                fenced_item_revision,
                offered_starts,
                grant,
                scope,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                acknowledges_incomplete_end
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "revision_current" { self.revision == expected_revision }
            guard "has_record" { self.weighing_record != AttentionWeighingRecord::NoRecord }
            guard "attempt_unaccounted_for_or_record_not_carried" {
                self.weighing_record == AttentionWeighingRecord::Started
                    || self.weighing_record == AttentionWeighingRecord::Unresolved
                    || self.weighing_record == AttentionWeighingRecord::EndedIncomplete
                    || record_epoch != ledger_epoch
                    || item_revision < self.weighed_item_revision
            }
            guard "a_standing_start_is_named_singly" {
                scope == AttentionReconciliationScope::NamedRecord
                    || (self.weighing_record != AttentionWeighingRecord::Started
                        && self.weighing_record != AttentionWeighingRecord::EndedIncomplete)
                    || record_epoch != ledger_epoch
            }
            guard "acknowledges_no_incomplete_end" { acknowledges_incomplete_end == false }
            guard "granted" { grant == AttentionReconciliationGrant::HostOperator }
            guard "fence_is_the_item_revision" { fenced_item_revision == item_revision }
            guard "reconciles_a_real_revision" { item_revision > 0 }
            guard "names_the_record_attempt" { self.weighing_starts == offered_starts }
            update {
                self.weighing_record = AttentionWeighingRecord::Baselined;
                self.weighed_item_revision = item_revision;
                self.marked_item_revision = 0;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingReconciled {
                item_revision: item_revision,
                starts: offered_starts
            }
        }

        // --- A start whose run ended without completing ---
        //
        // The runtime ended the input bound to a start without completing
        // it: a stop or a kill landed inside the turn, and at the next
        // start the input was refused or abandoned. Nothing in the ledger
        // says what the run did before it ended. The facts are raw: the
        // runtime's durable terminal receipt names the input of this very
        // start (`receipt_names_the_start`), says how it ended
        // (`terminal`) and how many times a request for it was staged
        // (`stage_attempts`). The machine makes the split. With any stage
        // attempt at all the effects are unknown: the record leaves
        // "started" for a state of its own, the started revision, the
        // count and the claim the start was made under are kept, nothing
        // is weighed, and the count of that start is kept on the record as
        // the marker of an end with unknown effects. No old request is
        // sent again, and no start is enabled for the started revision
        // under any count: a turn is owed only once a write by a named
        // writer other than the binding's target is on record past it (the
        // two mark arms below),
        // and otherwise the record waits for a reconciliation. A receipt
        // that is missing, unreadable or of another input is "none on
        // record" and has no arm; a completed run is settled by its
        // completion only; a binding that is not Active stays started and
        // is the operator's. Like every resolution it is taken only while
        // continuity is carried and on a record the ledger's evidence
        // carries.
        transition TurnEndedIncomplete {
            on input RecordAttentionTurnEnded {
                item_revision,
                offered_starts,
                observed_item_revision,
                terminal,
                stage_attempts,
                receipt_names_the_start,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "ends_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "ends_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "the_receipt_names_the_start" { receipt_names_the_start == true }
            guard "ended_without_completing" {
                terminal == AttentionRunTerminal::EndedWithoutCompleting
            }
            guard "a_request_was_staged" { stage_attempts != 0 }
            guard "no_mark_the_start_was_made_for_stands" {
                self.marked_item_revision == 0
                    || self.weighed_item_revision < self.marked_item_revision
            }
            update {
                self.weighing_record = AttentionWeighingRecord::EndedIncomplete;
                self.incomplete_end_starts = self.weighing_starts;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::EndedIncomplete,
                item_revision: item_revision
            }
        }

        // The same end with positive proof that no request ever left the
        // process: the receipt names the start, it ended without
        // completing, and its recorded count of stage attempts is zero.
        // The attempt started nothing, so the record is left exactly as
        // the withdrawal of a start leaves it: never weighed, the count
        // spent, the turn owed once under the next count. Nothing is
        // inferred from missing evidence: without the receipt neither arm
        // is taken.
        transition TurnEndedNeverStaged {
            on input RecordAttentionTurnEnded {
                item_revision,
                offered_starts,
                observed_item_revision,
                terminal,
                stage_attempts,
                receipt_names_the_start,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "ends_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "ends_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "the_receipt_names_the_start" { receipt_names_the_start == true }
            guard "ended_without_completing" {
                terminal == AttentionRunTerminal::EndedWithoutCompleting
            }
            guard "no_request_was_ever_staged" { stage_attempts == 0 }
            guard "no_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts == 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::NeverWeighed;
                self.weighed_item_revision = 0;
                self.marked_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::NeverWeighed,
                item_revision: 0
            }
        }

        // The mark of a write by a named writer other than the binding's
        // target, taken while a start is outstanding. Who wrote is a raw
        // fact of the mark, as the store read it from the origin of the
        // commit inside the write's own transaction: the arm takes only a
        // mark that names its writer, and only when the store's own
        // comparison says that writer is not the binding's target. A mark
        // that names nobody, and a mark that names the target, leave the
        // record as it is. It keeps the
        // record's state and stores the item's revision as the mark
        // reads it, only past the started revision, past what the store
        // recorded of the turn's own writes, and never lowered. It
        // reopens nothing and starts nothing. The completion of the start
        // keeps it, in every regime: one more turn is owed for that write.
        // The withdrawal and a reconciliation clear it.
        // If the start ends incomplete instead, the mark is what says
        // that a later revision is positively another's. Like every mark
        // it asks no claim and no continuity and is no resolution.
        transition MarkAnothersWriteWhileStarted {
            on input MarkAttentionUnweighed {
                expected_revision,
                item_revision,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                written_by,
                writer_is_the_bindings_target
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "the_write_is_positively_anothers" {
                written_by == AttentionWriteAttribution::AnotherThanAPursuer
            }
            guard "the_writer_is_not_the_bindings_target" {
                writer_is_the_bindings_target == false
            }
            guard "the_write_is_past_the_started_revision" {
                item_revision > self.weighed_item_revision
            }
            guard "the_mark_is_never_lowered" { item_revision > self.marked_item_revision }
            guard "the_write_is_past_the_turns_own_recorded_writes" {
                item_revision > self.own_writes_through_item_revision
            }
            update {
                self.marked_item_revision = item_revision;
            }
            to Active
            emit AttentionAnothersWriteMarked { item_revision: item_revision }
        }

        // The same mark on a record whose start ended incomplete: the one
        // thing that owes a turn there. A write nobody observed (made
        // while no pursuit ran) is not marked, and the record then stays
        // closed for the next observed write or a reconciliation: nothing
        // is inferred for it at a host's start.
        transition MarkAnothersWriteAfterIncompleteEnd {
            on input MarkAttentionUnweighed {
                expected_revision,
                item_revision,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                written_by,
                writer_is_the_bindings_target
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "ended_incomplete" {
                self.weighing_record == AttentionWeighingRecord::EndedIncomplete
            }
            guard "the_write_is_positively_anothers" {
                written_by == AttentionWriteAttribution::AnotherThanAPursuer
            }
            guard "the_writer_is_not_the_bindings_target" {
                writer_is_the_bindings_target == false
            }
            guard "the_write_is_past_the_started_revision" {
                item_revision > self.weighed_item_revision
            }
            guard "the_mark_is_never_lowered" { item_revision > self.marked_item_revision }
            update {
                self.marked_item_revision = item_revision;
            }
            to Active
            emit AttentionAnothersWriteMarked { item_revision: item_revision }
        }

        // The verdict over a record whose start ended incomplete, under a
        // claim that stands (a lost or a changed claim is answered by its
        // own arm first, as for a record that stands at a revision). With
        // no write by another marked past the started revision nothing is
        // owed, whether or not the item has moved: the machine cannot
        // tell another's write from the ended run's own.
        transition ClassifyWeighingEndedIncomplete {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "ended_incomplete" {
                self.weighing_record == AttentionWeighingRecord::EndedIncomplete
            }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "no_write_by_another_is_marked_past_the_start" {
                self.marked_item_revision <= self.weighed_item_revision
            }
            update {}
            to Active
            emit AttentionWeighingClassified {
                verdict: AttentionWeighingVerdict::EndedIncomplete
            }
        }

        // With a write by another marked past the started revision one
        // turn is owed: a distinct obligation, never the old one again.
        transition ClassifyWeighingOwedAfterIncompleteEnd {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "ended_incomplete" {
                self.weighing_record == AttentionWeighingRecord::EndedIncomplete
            }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "a_write_by_another_is_marked_past_the_start" {
                self.weighed_item_revision < self.marked_item_revision
            }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::Owed }
        }

        // The one start after an incomplete end: under every gate of a
        // first start (Active, the host's switch, continuity, a trusted
        // record, the claim that stands, the current projection, the
        // current count), and only when a write by another is marked past
        // the started revision. It is made at the item's revision, which
        // the mark never exceeds, so it is never a start at the revision
        // of the ended one; and under the next count, so the ended start's
        // count is never used again. It keeps the marker of the
        // incomplete end and the mark it was made for, and remembers the
        // record it was made over: if the start proves to have started
        // nothing (its withdrawal, or its end with proof that no request
        // was staged), the record is put back there, with the mark while
        // the claim it was made under stands. The completion of the start
        // clears the mark.
        transition TurnStartAfterIncompleteEnd {
            on input RecordAttentionTurnStart {
                expected_revision,
                projected_item_revision,
                item_revision,
                offered_starts,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere,
                turn_starts_enabled,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                exchange_depth
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            // Members that pursue one item answer each other's writes. A
            // turn started for a write that was made inside another turn
            // is one link further down a chain. Four links are started;
            // the fifth is not, and the record stays owed as it is until a
            // write that is no link of the chain owes its turn. A turn
            // that stands in no chain has depth 0 and is never refused
            // here.
            guard "exchange_within_limit" { exchange_depth <= 4 }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "weighs_the_current_item" { projected_item_revision == item_revision }
            guard "weighs_a_real_revision" { item_revision > 0 }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "offer_is_current" { self.weighing_starts == offered_starts }
            guard "ended_incomplete" {
                self.weighing_record == AttentionWeighingRecord::EndedIncomplete
            }
            guard "a_write_by_another_is_marked_past_the_start" {
                self.weighed_item_revision < self.marked_item_revision
            }
            guard "the_mark_is_not_ahead_of_the_item" {
                self.marked_item_revision <= item_revision
            }
            update {
                self.started_over_record = AttentionWeighingRecord::EndedIncomplete;
                self.started_over_item_revision = self.weighed_item_revision;
                self.weighing_record = AttentionWeighingRecord::Started;
                self.weighed_item_revision = item_revision;
                self.weighing_starts += 1;
                self.started_claimed_at_utc_ms = self.bound_claimed_at_utc_ms;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Started,
                item_revision: item_revision
            }
        }

        // The attempt ask after an incomplete end: the old start is over.
        // It is never handed over again, whatever de-duplication the
        // caller states.
        transition ClassifyAttemptEndedIncomplete {
            on input ClassifyAttentionAttempt {
                attempt_starts, handover_target_is_recorded, deduplication, item_revision,
                claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms, claim_held_elsewhere,
                turn_starts_enabled, continuity_carried, record_epoch, ledger_epoch,
                record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "ended_incomplete" {
                self.weighing_record == AttentionWeighingRecord::EndedIncomplete
            }
            update {}
            to Active
            emit AttentionAttemptClassified {
                verdict: AttentionAttemptVerdict::NotThisAttempt
            }
        }

        // The acknowledging reconciliation of a record that stands at an
        // incomplete end: the operator's attributed act on the named
        // record, with its own word that it acknowledges the end. It
        // leaves the record baselined at the item's revision, as the
        // ordinary reconciliation does, and clears the marker. It is
        // taken only on a record the ledger's evidence carries: a record
        // of an older epoch is first carried into the current one by the
        // ordinary reconciliation, which keeps the marker. It names the
        // count of the start that ended incomplete. An acknowledgment
        // says that the operator has seen the end; it never says that the
        // effects are known or safe.
        transition ReconcileAcknowledgingIncompleteEnd {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ReconcileAttentionWeighing {
                expected_revision,
                item_revision,
                fenced_item_revision,
                offered_starts,
                grant,
                scope,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                acknowledges_incomplete_end
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "ended_incomplete" {
                self.weighing_record == AttentionWeighingRecord::EndedIncomplete
            }
            guard "acknowledges_the_incomplete_end" { acknowledges_incomplete_end == true }
            guard "the_record_is_named" { scope == AttentionReconciliationScope::NamedRecord }
            guard "granted" { grant == AttentionReconciliationGrant::HostOperator }
            guard "fence_is_the_item_revision" { fenced_item_revision == item_revision }
            guard "reconciles_a_real_revision" { item_revision > 0 }
            guard "an_incomplete_end_is_on_record" { self.incomplete_end_starts != 0 }
            guard "names_the_start_that_ended_incomplete" {
                self.incomplete_end_starts == offered_starts
            }
            guard "no_write_by_another_is_marked" { self.marked_item_revision == 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::Baselined;
                self.weighed_item_revision = item_revision;
                self.marked_item_revision = 0;
                self.incomplete_end_starts = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingReconciled {
                item_revision: item_revision,
                starts: offered_starts
            }
            emit AttentionIncompleteEndAcknowledged {
                starts: offered_starts,
                kept_marked_item_revision: self.marked_item_revision
            }
        }

        // The acknowledgment of an incomplete end the record has moved on
        // from: the completion of a later start or an ordinary
        // reconciliation kept the marker. The same act with the same
        // word clears the marker and settles the record as the arm above
        // does: baselined at the item's revision. Nothing written before
        // the acknowledgment and named for nobody owes a turn; from then
        // on the ordinary rule reads the item. Like the arm above it is
        // taken only while no write by another is marked: a marked write
        // is owed work, and the acknowledgment keeps it (the two arms at
        // the end). It is not taken while a later start is outstanding:
        // that start's own end, or its reconciliation, comes first, and
        // the machine says so with an effect of its own.
        transition AcknowledgeIncompleteEnd {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ReconcileAttentionWeighing {
                expected_revision,
                item_revision,
                fenced_item_revision,
                offered_starts,
                grant,
                scope,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                acknowledges_incomplete_end
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "no_incomplete_end_stands" {
                self.weighing_record != AttentionWeighingRecord::EndedIncomplete
            }
            guard "no_later_start_is_outstanding" {
                self.weighing_record != AttentionWeighingRecord::Started
            }
            guard "acknowledges_the_incomplete_end" { acknowledges_incomplete_end == true }
            guard "the_record_is_named" { scope == AttentionReconciliationScope::NamedRecord }
            guard "granted" { grant == AttentionReconciliationGrant::HostOperator }
            guard "fence_is_the_item_revision" { fenced_item_revision == item_revision }
            guard "reconciles_a_real_revision" { item_revision > 0 }
            guard "an_incomplete_end_is_on_record" { self.incomplete_end_starts != 0 }
            guard "names_the_start_that_ended_incomplete" {
                self.incomplete_end_starts == offered_starts
            }
            guard "no_write_by_another_is_marked" { self.marked_item_revision == 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::Baselined;
                self.weighed_item_revision = item_revision;
                self.marked_item_revision = 0;
                self.incomplete_end_starts = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingReconciled {
                item_revision: item_revision,
                starts: offered_starts
            }
            emit AttentionIncompleteEndAcknowledged {
                starts: offered_starts,
                kept_marked_item_revision: self.marked_item_revision
            }
        }

        // --- While an incomplete end stands unacknowledged ---
        //
        // The marker of an incomplete end (`incomplete_end_starts` above
        // zero) outlives the record's state: an ordinary reconciliation
        // leaves the record baselined with the marker, and the completion
        // of a later start leaves it weighed with the marker. As long as
        // the marker stands, the ordinary rule ("the item moved past the
        // revision the record stands at") owes nothing: the machine cannot
        // tell a write nobody is named for, or a write made before the
        // baseline, from what the ended run left behind, and a baseline is
        // no permission to start for them. Such a record opens for one
        // thing only: a mark that names its writer, another than the
        // binding's target, past the revision the record stands at. No
        // start is made under the marker without such a mark: the first
        // start's arm is not taken, and a start that proved to have
        // started nothing puts the record back where it stood. Only the
        // acknowledgment of the incomplete end, the operator's own
        // attributed act, brings the ordinary rule back. It settles the
        // record at the item's revision, so nothing written before it and
        // named for nobody owes a turn; a write that is marked when it is
        // taken was owed and stays owed.

        // The completion of a start during which a write by another was
        // marked past the started revision, when the store recorded no own
        // write of the turn: the record is weighed at the started
        // revision and the mark is kept as it is stored, in every regime.
        // One more turn is owed for that write: by the ordinary rule where
        // no incomplete end stands unacknowledged (the record stands
        // behind the item), and by the mark itself under the marker, where
        // it is the only thing that owes the next turn. What the turn's
        // caller says of how far the turn wrote is not read, so no caller
        // clears a mark.
        transition TurnCompletedKeepingAnothersMark {
            per_phase [Active, Paused, Superseded, Stopped]
            on input RecordAttentionTurnCompleted {
                item_revision,
                offered_starts,
                observed_item_revision,
                weighed_through_item_revision,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "completes_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "completes_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "the_store_recorded_no_write_of_the_turn" {
                self.own_writes_through_item_revision == 0
            }
            guard "a_write_by_another_is_marked_past_the_started_revision" {
                self.marked_item_revision > self.weighed_item_revision
            }
            update {
                self.weighing_record = AttentionWeighingRecord::Weighed;
                self.weighed_item_revision = item_revision;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Weighed,
                item_revision: item_revision
            }
        }

        // The named mark on a record that stands at a revision while the
        // marker stands: the same facts and the same bounds as the mark
        // after an incomplete end. It keeps the record's state and stores
        // the item's revision, only past the revision the record stands
        // at and never lowered. A mark that names nobody, or names the
        // binding's target, has no arm here, and the unweighed mark is not
        // taken under the marker: such a mark is refused and nothing is
        // owed for it.
        transition MarkAnothersWriteWhileTheMarkerStands {
            on input MarkAttentionUnweighed {
                expected_revision,
                item_revision,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                written_by,
                writer_is_the_bindings_target
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "stands_at_a_revision" {
                self.weighing_record == AttentionWeighingRecord::Baselined
                    || self.weighing_record == AttentionWeighingRecord::Weighed
            }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "the_write_is_positively_anothers" {
                written_by == AttentionWriteAttribution::AnotherThanAPursuer
            }
            guard "the_writer_is_not_the_bindings_target" {
                writer_is_the_bindings_target == false
            }
            guard "the_write_is_past_the_revision_the_record_stands_at" {
                item_revision > self.weighed_item_revision
            }
            guard "the_mark_is_never_lowered" { item_revision > self.marked_item_revision }
            update {
                self.marked_item_revision = item_revision;
            }
            to Active
            emit AttentionAnothersWriteMarked { item_revision: item_revision }
        }

        // The verdict over a record that stands behind its item while the
        // marker stands, under a claim that stands. With no named write
        // marked past the revision the record stands at nothing is owed,
        // however far the item moved: it is the closed answer of an
        // incomplete end.
        transition ClassifyWeighingClosedWhileTheMarkerStands {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "stands_at_a_revision" {
                self.weighing_record == AttentionWeighingRecord::Baselined
                    || self.weighing_record == AttentionWeighingRecord::Weighed
            }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "item_moved_since_the_weighing" { self.weighed_item_revision < item_revision }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "no_write_by_another_is_marked_past_the_record" {
                self.marked_item_revision <= self.weighed_item_revision
            }
            update {}
            to Active
            emit AttentionWeighingClassified {
                verdict: AttentionWeighingVerdict::EndedIncomplete
            }
        }

        // With a named write marked past the revision the record stands
        // at, one turn is owed.
        transition ClassifyWeighingOwedWhileTheMarkerStands {
            on input ClassifyAttentionWeighing {
                item_revision, claimed_at_utc_ms, lease_expires_at_utc_ms, now_utc_ms,
                claim_held_elsewhere, turn_starts_enabled, continuity_carried, record_epoch,
                ledger_epoch, record_names_binding
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "stands_at_a_revision" {
                self.weighing_record == AttentionWeighingRecord::Baselined
                    || self.weighing_record == AttentionWeighingRecord::Weighed
            }
            guard "claim_not_lost" {
                attention_claim_not_lost(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "item_moved_since_the_weighing" { self.weighed_item_revision < item_revision }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "a_write_by_another_is_marked_past_the_record" {
                self.weighed_item_revision < self.marked_item_revision
            }
            update {}
            to Active
            emit AttentionWeighingClassified { verdict: AttentionWeighingVerdict::Owed }
        }

        // The one start such a mark owes: under every gate of a first
        // start, on a record that stands at a revision with the marker,
        // and only when a named write is marked past that revision. It is
        // made at the item's revision, which the mark never exceeds, under
        // the next count. Like the start that follows an incomplete end
        // directly, it keeps the marker and the mark it was made for, and
        // remembers the record it was made over: if the start proves to
        // have started nothing, the record is put back there.
        transition TurnStartWhileTheMarkerStands {
            on input RecordAttentionTurnStart {
                expected_revision,
                projected_item_revision,
                item_revision,
                offered_starts,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere,
                turn_starts_enabled,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                exchange_depth
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            // Members that pursue one item answer each other's writes. A
            // turn started for a write that was made inside another turn
            // is one link further down a chain. Four links are started;
            // the fifth is not, and the record stays owed as it is until a
            // write that is no link of the chain owes its turn. A turn
            // that stands in no chain has depth 0 and is never refused
            // here.
            guard "exchange_within_limit" { exchange_depth <= 4 }
            guard "turn_starts_enabled" { turn_starts_enabled == true }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "weighs_the_current_item" { projected_item_revision == item_revision }
            guard "weighs_a_real_revision" { item_revision > 0 }
            guard "claim_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            guard "offer_is_current" { self.weighing_starts == offered_starts }
            guard "stands_at_a_revision" {
                self.weighing_record == AttentionWeighingRecord::Baselined
                    || self.weighing_record == AttentionWeighingRecord::Weighed
            }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "a_write_by_another_is_marked_past_the_record" {
                self.weighed_item_revision < self.marked_item_revision
            }
            guard "the_mark_is_not_ahead_of_the_item" {
                self.marked_item_revision <= item_revision
            }
            update {
                self.started_over_record = self.weighing_record;
                self.started_over_item_revision = self.weighed_item_revision;
                self.weighing_record = AttentionWeighingRecord::Started;
                self.weighed_item_revision = item_revision;
                self.weighing_starts += 1;
                self.started_claimed_at_utc_ms = self.bound_claimed_at_utc_ms;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Started,
                item_revision: item_revision
            }
        }

        // The withdrawal of a start made under the marker, with the proof
        // in the same step that nothing was handed over and that the
        // obligation is the one the start was made for: the binding is
        // Active and the claim the record is bound to (the claim the start
        // was made under) still stands as observed now. The record is put
        // back to the value and the revision it was started over, and the
        // mark stands as it stood: the named write still owes its one
        // turn, by the arm that asks for the mark. The withdrawn start's
        // count stays spent, so the next start is made under the next
        // count and nothing of the withdrawn one can settle it.
        transition WithdrawTurnStartRestoringTheMark {
            on input WithdrawAttentionTurnStart {
                item_revision,
                offered_starts,
                observed_item_revision,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "withdraws_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "withdraws_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "the_start_was_made_under_the_marker" {
                self.started_over_record != AttentionWeighingRecord::NoRecord
            }
            guard "the_claim_the_start_was_made_under_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            update {
                self.weighing_record = self.started_over_record;
                self.weighed_item_revision = self.started_over_item_revision;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: self.weighing_record,
                item_revision: self.weighed_item_revision
            }
        }

        // The same withdrawal when the claim the start was made under no
        // longer stands: the record is put back where it stood, and the
        // mark is not. That is the record before the named write was
        // marked: closed until a new named write or the acknowledgment.
        transition WithdrawTurnStartUnderTheMarker {
            on input WithdrawAttentionTurnStart {
                item_revision,
                offered_starts,
                observed_item_revision,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "withdraws_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "withdraws_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "the_start_was_made_under_the_marker" {
                self.started_over_record != AttentionWeighingRecord::NoRecord
            }
            guard "the_claim_the_start_was_made_under_does_not_stand" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                ) == false
            }
            update {
                self.weighing_record = self.started_over_record;
                self.weighed_item_revision = self.started_over_item_revision;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.marked_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: self.weighing_record,
                item_revision: self.weighed_item_revision
            }
        }

        // And on a binding that is no longer Active, whatever its claim:
        // the record is put back where it stood without the mark.
        transition WithdrawTurnStartUnderTheMarkerNotActive {
            per_phase [Paused, Superseded, Stopped]
            on input WithdrawAttentionTurnStart {
                item_revision,
                offered_starts,
                observed_item_revision,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "withdraws_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "withdraws_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "the_start_was_made_under_the_marker" {
                self.started_over_record != AttentionWeighingRecord::NoRecord
            }
            update {
                self.weighing_record = self.started_over_record;
                self.weighed_item_revision = self.started_over_item_revision;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.marked_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Paused
            emit AttentionWeighingRecorded {
                record: self.weighing_record,
                item_revision: self.weighed_item_revision
            }
        }

        // The end of a start made under the marker with positive proof
        // that no request was ever staged (the receipt names the start, it
        // ended without completing, zero stage attempts), while the claim
        // the start was made under stands: as its withdrawal, the record
        // is put back where it stood with the mark.
        transition TurnEndedNeverStagedRestoringTheMark {
            on input RecordAttentionTurnEnded {
                item_revision,
                offered_starts,
                observed_item_revision,
                terminal,
                stage_attempts,
                receipt_names_the_start,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "ends_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "ends_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "the_receipt_names_the_start" { receipt_names_the_start == true }
            guard "ended_without_completing" {
                terminal == AttentionRunTerminal::EndedWithoutCompleting
            }
            guard "no_request_was_ever_staged" { stage_attempts == 0 }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "the_start_was_made_under_the_marker" {
                self.started_over_record != AttentionWeighingRecord::NoRecord
            }
            guard "the_claim_the_start_was_made_under_stands" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                )
            }
            update {
                self.weighing_record = self.started_over_record;
                self.weighed_item_revision = self.started_over_item_revision;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: self.weighing_record,
                item_revision: self.weighed_item_revision
            }
        }

        // The same end when the claim no longer stands: put back where it
        // stood, without the mark.
        transition TurnEndedNeverStagedUnderTheMarker {
            on input RecordAttentionTurnEnded {
                item_revision,
                offered_starts,
                observed_item_revision,
                terminal,
                stage_attempts,
                receipt_names_the_start,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "ends_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "ends_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "the_receipt_names_the_start" { receipt_names_the_start == true }
            guard "ended_without_completing" {
                terminal == AttentionRunTerminal::EndedWithoutCompleting
            }
            guard "no_request_was_ever_staged" { stage_attempts == 0 }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "the_start_was_made_under_the_marker" {
                self.started_over_record != AttentionWeighingRecord::NoRecord
            }
            guard "the_claim_the_start_was_made_under_does_not_stand" {
                attention_claim_stands(
                    self.bound_claimed_at_utc_ms,
                    claimed_at_utc_ms,
                    lease_expires_at_utc_ms,
                    now_utc_ms,
                    claim_held_elsewhere
                ) == false
            }
            update {
                self.weighing_record = self.started_over_record;
                self.weighed_item_revision = self.started_over_item_revision;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.marked_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: self.weighing_record,
                item_revision: self.weighed_item_revision
            }
        }

        // The incomplete end of a start made under the marker whose mark
        // is the one it was started for (at or before the started
        // revision): that named write was attempted, with effects unknown,
        // and is never owed again, so the mark is cleared with the end. A
        // newer mark, taken during the start, is past the started revision
        // and is kept by `TurnEndedIncomplete`.
        transition TurnEndedIncompleteOverItsOwnMark {
            on input RecordAttentionTurnEnded {
                item_revision,
                offered_starts,
                observed_item_revision,
                terminal,
                stage_attempts,
                receipt_names_the_start,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                claim_held_elsewhere
            }
            guard "active" { self.lifecycle_phase == Phase::Active }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "ends_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "ends_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "the_receipt_names_the_start" { receipt_names_the_start == true }
            guard "ended_without_completing" {
                terminal == AttentionRunTerminal::EndedWithoutCompleting
            }
            guard "a_request_was_staged" { stage_attempts != 0 }
            guard "a_mark_stands" { self.marked_item_revision != 0 }
            guard "the_mark_is_the_one_the_start_was_made_for" {
                self.marked_item_revision <= self.weighed_item_revision
            }
            update {
                self.weighing_record = AttentionWeighingRecord::EndedIncomplete;
                self.incomplete_end_starts = self.weighing_starts;
                self.marked_item_revision = 0;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::EndedIncomplete,
                item_revision: item_revision
            }
        }

        // The acknowledgment while a write by another is marked past the
        // revision the record stands at. That write is owed work: it was
        // owed before the acknowledgment and is owed after it. The
        // acknowledgment replays nothing of the ended start and removes
        // nothing that is owed. On a record that still stands at the
        // incomplete end the record is left baselined at the ended
        // start's revision, with the mark and without the marker: the
        // ordinary rule then owes one turn for the item as it stands, and
        // the first start's arm clears the mark, so that write is never
        // owed twice.
        transition ReconcileAcknowledgingIncompleteEndKeepingAnothersMark {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ReconcileAttentionWeighing {
                expected_revision,
                item_revision,
                fenced_item_revision,
                offered_starts,
                grant,
                scope,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                acknowledges_incomplete_end
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "ended_incomplete" {
                self.weighing_record == AttentionWeighingRecord::EndedIncomplete
            }
            guard "acknowledges_the_incomplete_end" { acknowledges_incomplete_end == true }
            guard "the_record_is_named" { scope == AttentionReconciliationScope::NamedRecord }
            guard "granted" { grant == AttentionReconciliationGrant::HostOperator }
            guard "fence_is_the_item_revision" { fenced_item_revision == item_revision }
            guard "reconciles_a_real_revision" { item_revision > 0 }
            guard "an_incomplete_end_is_on_record" { self.incomplete_end_starts != 0 }
            guard "names_the_start_that_ended_incomplete" {
                self.incomplete_end_starts == offered_starts
            }
            guard "a_write_by_another_is_marked" { self.marked_item_revision != 0 }
            update {
                self.weighing_record = AttentionWeighingRecord::Baselined;
                self.incomplete_end_starts = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingReconciled {
                item_revision: self.weighed_item_revision,
                starts: offered_starts
            }
            emit AttentionIncompleteEndAcknowledged {
                starts: offered_starts,
                kept_marked_item_revision: self.marked_item_revision
            }
        }

        // The same on a record that moved on and stands at a revision
        // with a write by another marked past it: the marker is cleared
        // and nothing else changes. The record stands behind its item by
        // the ordinary rule, which owes the one turn.
        transition AcknowledgeIncompleteEndKeepingAnothersMark {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ReconcileAttentionWeighing {
                expected_revision,
                item_revision,
                fenced_item_revision,
                offered_starts,
                grant,
                scope,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                acknowledges_incomplete_end
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "no_incomplete_end_stands" {
                self.weighing_record != AttentionWeighingRecord::EndedIncomplete
            }
            guard "no_later_start_is_outstanding" {
                self.weighing_record != AttentionWeighingRecord::Started
            }
            guard "acknowledges_the_incomplete_end" { acknowledges_incomplete_end == true }
            guard "the_record_is_named" { scope == AttentionReconciliationScope::NamedRecord }
            guard "granted" { grant == AttentionReconciliationGrant::HostOperator }
            guard "fence_is_the_item_revision" { fenced_item_revision == item_revision }
            guard "reconciles_a_real_revision" { item_revision > 0 }
            guard "an_incomplete_end_is_on_record" { self.incomplete_end_starts != 0 }
            guard "names_the_start_that_ended_incomplete" {
                self.incomplete_end_starts == offered_starts
            }
            guard "a_write_by_another_is_marked" { self.marked_item_revision != 0 }
            update {
                self.incomplete_end_starts = 0;
            }
            to Active
            emit AttentionIncompleteEndAcknowledged {
                starts: offered_starts,
                kept_marked_item_revision: self.marked_item_revision
            }
        }

        // The acknowledgment asked while a later start of the binding is
        // outstanding: it is not taken and nothing changes. A started
        // record cannot be settled at the item's revision without either
        // replaying or dropping what that start is doing, so the start's
        // own end (its completion, its withdrawal, its end without
        // completing) or its ordinary reconciliation comes first. The
        // machine answers with an effect of its own, naming the count of
        // the outstanding start, and the store hands it on as a typed
        // refusal.
        transition AcknowledgeIncompleteEndAwaitsTheLaterStart {
            per_phase [Active, Paused, Superseded, Stopped]
            on input ReconcileAttentionWeighing {
                expected_revision,
                item_revision,
                fenced_item_revision,
                offered_starts,
                grant,
                scope,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                acknowledges_incomplete_end
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "a_later_start_is_outstanding" {
                self.weighing_record == AttentionWeighingRecord::Started
            }
            guard "acknowledges_the_incomplete_end" { acknowledges_incomplete_end == true }
            guard "the_record_is_named" { scope == AttentionReconciliationScope::NamedRecord }
            guard "granted" { grant == AttentionReconciliationGrant::HostOperator }
            guard "fence_is_the_item_revision" { fenced_item_revision == item_revision }
            guard "reconciles_a_real_revision" { item_revision > 0 }
            guard "an_incomplete_end_is_on_record" { self.incomplete_end_starts != 0 }
            guard "names_the_start_that_ended_incomplete" {
                self.incomplete_end_starts == offered_starts
            }
            update {}
            to Active
            emit AttentionIncompleteEndAcknowledgmentDeferred {
                outstanding_starts: self.weighing_starts
            }
        }

        // --- The started turn's own writes ---
        //
        // A write to the item by the binding's own target while its turn is
        // started, as the store tells it inside that write's own
        // transaction and nowhere else. The record stays "started" at the
        // started revision; the revision the write made is recorded in a
        // member of its own, and only while the chain from the started
        // revision is unbroken: the write is exactly the next revision
        // after the last one recorded (after the started revision when
        // none is), it is not past the item, and no write by another is
        // marked past the started revision. A write by anybody else in
        // between breaks the chain for good: a named one is marked and
        // refuses every later own write here, an unnamed one leaves a
        // revision nobody recorded, which the next own write does not
        // follow. A mark at or below the started revision is the one a
        // start under the marker was made for and stops nothing. It is
        // taken while the binding is paused as well, like the same input on
        // a record that stands at a revision, and it asks no claim and no
        // continuity: it starts nothing and raises no count.
        transition WeighPursuerWriteStarted {
            per_phase [Active, Paused]
            on input WeighAttentionPursuerWrite {
                expected_revision,
                item_revision,
                written_item_revision,
                record_epoch,
                ledger_epoch,
                record_names_binding
            }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "revision_current" { self.revision == expected_revision }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "the_write_is_not_past_the_item" { written_item_revision <= item_revision }
            guard "the_chain_from_the_started_revision_is_unbroken" {
                (self.own_writes_through_item_revision == 0
                    && written_item_revision == self.weighed_item_revision + 1)
                    || (self.own_writes_through_item_revision != 0
                        && written_item_revision == self.own_writes_through_item_revision + 1)
            }
            guard "no_write_by_another_is_marked_past_the_started_revision" {
                self.marked_item_revision <= self.weighed_item_revision
            }
            update {
                self.own_writes_through_item_revision = written_item_revision;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Started,
                item_revision: self.weighed_item_revision
            }
        }

        // The completion of a started turn whose own writes the store
        // recorded: the record is left weighed at the last revision of that
        // chain, so the turn's own writes owe no turn and whatever was
        // written past the chain still does. The caller's weighed-through
        // value is not read. A mark at or below the started revision is the
        // one the start was made for, and the turn weighed it: it is
        // cleared. An item that reads behind what the store recorded (a
        // store put back to an earlier copy) completes nothing: no
        // completion leaves a record ahead of its item, and the record
        // then waits, started, for a reconciliation. The effect names the
        // revision the record is left at, as every weighing effect does:
        // it is read after the update.
        transition TurnCompletedOverItsOwnWrites {
            per_phase [Active, Paused, Superseded, Stopped]
            on input RecordAttentionTurnCompleted {
                item_revision,
                offered_starts,
                observed_item_revision,
                weighed_through_item_revision,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "completes_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "completes_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "the_store_recorded_writes_of_the_turn" {
                self.own_writes_through_item_revision != 0
            }
            guard "the_recorded_writes_are_not_ahead_of_the_item" {
                self.own_writes_through_item_revision <= observed_item_revision
            }
            guard "no_write_by_another_is_marked_past_the_started_revision" {
                self.marked_item_revision <= self.weighed_item_revision
            }
            update {
                self.weighing_record = AttentionWeighingRecord::Weighed;
                self.weighed_item_revision = self.own_writes_through_item_revision;
                self.marked_item_revision = 0;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Weighed,
                item_revision: self.weighed_item_revision
            }
        }

        // The same completion when a write by another was marked past the
        // started revision during the turn: that write broke the chain, so
        // the store recorded nothing past it, and the mark is kept as it is
        // stored. One more turn is owed for it.
        transition TurnCompletedOverItsOwnWritesKeepingAnothersMark {
            per_phase [Active, Paused, Superseded, Stopped]
            on input RecordAttentionTurnCompleted {
                item_revision,
                offered_starts,
                observed_item_revision,
                weighed_through_item_revision,
                continuity_carried,
                record_epoch,
                ledger_epoch,
                record_names_binding
            }
            guard "continuity_carried" { continuity_carried == true }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= observed_item_revision
            }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "completes_the_started_revision" { self.weighed_item_revision == item_revision }
            guard "completes_its_own_start" { self.weighing_starts == offered_starts + 1 }
            guard "the_store_recorded_writes_of_the_turn" {
                self.own_writes_through_item_revision != 0
            }
            guard "the_recorded_writes_are_not_ahead_of_the_item" {
                self.own_writes_through_item_revision <= observed_item_revision
            }
            guard "a_write_by_another_is_marked_past_the_started_revision" {
                self.marked_item_revision > self.weighed_item_revision
            }
            update {
                self.weighing_record = AttentionWeighingRecord::Weighed;
                self.weighed_item_revision = self.own_writes_through_item_revision;
                self.started_over_record = AttentionWeighingRecord::NoRecord;
                self.started_over_item_revision = 0;
                self.own_writes_through_item_revision = 0;
            }
            to Active
            emit AttentionWeighingRecorded {
                record: AttentionWeighingRecord::Weighed,
                item_revision: self.weighed_item_revision
            }
        }

        // --- The mark of another's write on a paused binding ---
        //
        // A pause stops starts; it does not make another's write unowed.
        // Wherever a stored mark is what owes the turn (a started record,
        // a record whose start ended incomplete, a record that stands at a
        // revision while an incomplete end stands unacknowledged), the
        // mark of a write by a named writer other than the binding's
        // target is taken on a paused binding too, with the same guards as
        // on an active one: it names its writer, the store's comparison
        // says the writer is not the target, and it is taken only past the
        // revision the record stands at, past the mark that stands and, on
        // a started record, past what the store recorded of the turn's own
        // writes. It keeps the record's state and the binding paused, and
        // nothing starts on it: no start has an arm for a paused binding,
        // so the mark waits for the resume. The unweighed mark is not
        // taken on a paused binding: it stores no mark, and a record that
        // stands at a revision owes its turn after the resume by standing
        // behind the item.
        transition MarkAnothersWriteWhileStartedPaused {
            on input MarkAttentionUnweighed {
                expected_revision,
                item_revision,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                written_by,
                writer_is_the_bindings_target
            }
            guard "paused" { self.lifecycle_phase == Phase::Paused }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "started" { self.weighing_record == AttentionWeighingRecord::Started }
            guard "the_write_is_positively_anothers" {
                written_by == AttentionWriteAttribution::AnotherThanAPursuer
            }
            guard "the_writer_is_not_the_bindings_target" {
                writer_is_the_bindings_target == false
            }
            guard "the_write_is_past_the_started_revision" {
                item_revision > self.weighed_item_revision
            }
            guard "the_mark_is_never_lowered" { item_revision > self.marked_item_revision }
            guard "the_write_is_past_the_turns_own_recorded_writes" {
                item_revision > self.own_writes_through_item_revision
            }
            update {
                self.marked_item_revision = item_revision;
            }
            to Paused
            emit AttentionAnothersWriteMarked { item_revision: item_revision }
        }

        transition MarkAnothersWriteAfterIncompleteEndPaused {
            on input MarkAttentionUnweighed {
                expected_revision,
                item_revision,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                written_by,
                writer_is_the_bindings_target
            }
            guard "paused" { self.lifecycle_phase == Phase::Paused }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "ended_incomplete" {
                self.weighing_record == AttentionWeighingRecord::EndedIncomplete
            }
            guard "the_write_is_positively_anothers" {
                written_by == AttentionWriteAttribution::AnotherThanAPursuer
            }
            guard "the_writer_is_not_the_bindings_target" {
                writer_is_the_bindings_target == false
            }
            guard "the_write_is_past_the_started_revision" {
                item_revision > self.weighed_item_revision
            }
            guard "the_mark_is_never_lowered" { item_revision > self.marked_item_revision }
            update {
                self.marked_item_revision = item_revision;
            }
            to Paused
            emit AttentionAnothersWriteMarked { item_revision: item_revision }
        }

        transition MarkAnothersWriteWhileTheMarkerStandsPaused {
            on input MarkAttentionUnweighed {
                expected_revision,
                item_revision,
                claimed_at_utc_ms,
                lease_expires_at_utc_ms,
                now_utc_ms,
                record_epoch,
                ledger_epoch,
                record_names_binding,
                written_by,
                writer_is_the_bindings_target
            }
            guard "paused" { self.lifecycle_phase == Phase::Paused }
            guard "record_epoch_current" { record_epoch == ledger_epoch }
            guard "record_names_this_binding" { record_names_binding == true }
            guard "record_not_ahead_of_the_item" {
                self.weighed_item_revision <= item_revision
            }
            guard "revision_current" { self.revision == expected_revision }
            guard "stands_at_a_revision" {
                self.weighing_record == AttentionWeighingRecord::Baselined
                    || self.weighing_record == AttentionWeighingRecord::Weighed
            }
            guard "an_incomplete_end_stands_unacknowledged" { self.incomplete_end_starts != 0 }
            guard "the_write_is_positively_anothers" {
                written_by == AttentionWriteAttribution::AnotherThanAPursuer
            }
            guard "the_writer_is_not_the_bindings_target" {
                writer_is_the_bindings_target == false
            }
            guard "the_write_is_past_the_revision_the_record_stands_at" {
                item_revision > self.weighed_item_revision
            }
            guard "the_mark_is_never_lowered" { item_revision > self.marked_item_revision }
            update {
                self.marked_item_revision = item_revision;
            }
            to Paused
            emit AttentionAnothersWriteMarked { item_revision: item_revision }
        }
    }
}

impl serde::Serialize for WorkAttentionLifecycleState {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Superseded => "superseded",
            Self::Stopped => "stopped",
        })
    }
}

impl<'de> serde::Deserialize<'de> for WorkAttentionLifecycleState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        match value.as_str() {
            "active" | "Active" => Ok(Self::Active),
            "paused" | "Paused" => Ok(Self::Paused),
            "superseded" | "Superseded" => Ok(Self::Superseded),
            "stopped" | "Stopped" => Ok(Self::Stopped),
            other => Err(serde::de::Error::custom(format!(
                "invalid WorkAttentionLifecycleState `{other}`"
            ))),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct WorkAttentionLifecycleMachineStateWire {
    lifecycle_phase: WorkAttentionLifecycleState,
    revision: u64,
    #[serde(default)]
    paused_until_utc_ms: Option<u64>,
    #[serde(default)]
    superseded_by_binding_key: Option<WorkAttentionBindingKey>,
    #[serde(default)]
    terminal_at_utc_ms: Option<u64>,
}

impl From<&WorkAttentionLifecycleMachineState> for WorkAttentionLifecycleMachineStateWire {
    fn from(state: &WorkAttentionLifecycleMachineState) -> Self {
        Self {
            lifecycle_phase: state.lifecycle_phase,
            revision: state.revision,
            paused_until_utc_ms: state.paused_until_utc_ms,
            superseded_by_binding_key: state.superseded_by_binding_key.clone(),
            terminal_at_utc_ms: state.terminal_at_utc_ms,
        }
    }
}

impl From<WorkAttentionLifecycleMachineStateWire> for WorkAttentionLifecycleMachineState {
    fn from(wire: WorkAttentionLifecycleMachineStateWire) -> Self {
        Self {
            lifecycle_phase: wire.lifecycle_phase,
            revision: wire.revision,
            paused_until_utc_ms: wire.paused_until_utc_ms,
            superseded_by_binding_key: wire.superseded_by_binding_key,
            terminal_at_utc_ms: wire.terminal_at_utc_ms,
            // The weighing record is not part of the stored binding: a state
            // read from the wire carries the init values, and the wire form
            // above never writes the ten members.
            weighing_record: AttentionWeighingRecord::NoRecord,
            weighed_item_revision: 0,
            bound_claimed_at_utc_ms: 0,
            weighing_starts: 0,
            started_claimed_at_utc_ms: 0,
            incomplete_end_starts: 0,
            marked_item_revision: 0,
            started_over_record: AttentionWeighingRecord::NoRecord,
            started_over_item_revision: 0,
            own_writes_through_item_revision: 0,
        }
    }
}

impl serde::Serialize for WorkAttentionLifecycleMachineState {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        WorkAttentionLifecycleMachineStateWire::from(self).serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for WorkAttentionLifecycleMachineState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        WorkAttentionLifecycleMachineStateWire::deserialize(deserializer).map(Self::from)
    }
}
