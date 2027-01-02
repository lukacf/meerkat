//! The host operator's reconciliation of one binding's weighing record: the
//! entry a host calls.
//!
//! The attention weighing ledger (`store::attention_weighing`) leaves some
//! records for an explicit, attributed act: a record at "started" whose
//! completion never comes, an "unresolved" record, a record of an older
//! ledger epoch, a record ahead of its item. `WorkAttentionLifecycleMachine`
//! owns that act (`ReconcileWeighing`) and its one result: the record is left
//! baselined at the item's revision with its count kept. There is no second
//! outcome to choose from, so the operator states none.
//!
//! This module is the door to that act for a host: it hands the operator's
//! statement to the store's reconciliation as it was given, with the host's
//! grant, and gives the store's answer back as a typed value. It compares
//! nothing: the binding revision, the item revision and the start count the
//! operator names are the machine's to check against what the store reads.
//! Every refusal is the store's or the machine's own, by kind.
//!
//! Two more entries stand beside it, and they decide nothing either. The
//! records that await a reconciliation are read from the ledger as the
//! ledger itself reads them
//! ([`SqliteWorkGraphStore::attention_ledger_records_awaiting_reconciliation`]):
//! a record is in that list exactly when the machine's own reconciliation
//! arm takes a dry run of it, so a host lists and applies what the read
//! returns and selects nothing itself. And the ledger's namespaces are
//! listed with their row counts
//! ([`SqliteWorkGraphStore::attention_ledger_namespace_rows`]), which also
//! says, before any record, whether the ledger takes a resolution at all.
//!
//! A resolution is the witness holder's. On a ledger a continuity witness
//! is enrolled for, a reconciliation and both reads go through a store
//! handle that holds the witness, and are refused typed through one that
//! does not; a reconciliation is taken only while the witness carries the
//! ledger. A ledger that is not carried opens by a declared restore only,
//! so an operator's order is fixed: the declared restore with the witness
//! first, then the reconciliations.
//!
//! A host that calls [`SqliteWorkGraphStore::reconcile_attention_ledger_record`]
//! is saying that its operator made the act: the call carries the grant
//! `HostOperator`. What makes a caller the host's operator is the host's to
//! establish before it calls (an offline command run on the state directory,
//! or an access right checked at a door); it is not decided here.
//!
//! A host whose runtime has the store open reconciles through its service
//! ([`crate::WorkGraphService::reconcile_attention_ledger_record`]): the
//! statement goes to the store the service was built over, which is the
//! handle that holds the host's witness, by the store trait's entry.

#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
use chrono::Utc;
use serde::Serialize;

#[cfg(not(target_arch = "wasm32"))]
use super::SqliteWorkGraphStore;
#[cfg(not(target_arch = "wasm32"))]
use super::attention_weighing::{AttentionLedgerError, AttentionReconciliation};
use crate::WorkGraphError;
use crate::attention_weighing_view::{AttentionWeighingRecordValue, AttentionWeighingVerdictValue};
use crate::machines::work_attention_lifecycle as attention_dsl;
use crate::types::{WorkAttentionBindingId, WorkAttentionStatus, WorkItemId, WorkNamespace};

/// What a reconciliation reaches for. It is handed to the machine as it is
/// given, and the machine guards it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReconciliationScope {
    /// One record the operator names and judges: any record a
    /// reconciliation takes, a standing start included.
    #[default]
    NamedRecord,
    /// One of the records a ledger left behind a boundary (an opt-in over
    /// older goals, a declared restore): unresolved records and records the
    /// ledger's evidence does not carry. The machine refuses, under this
    /// scope, a record started in the ledger's current epoch: that is an
    /// attempt whose end only its own actor can judge.
    RecordsBehindTheBoundary,
}

impl From<AttentionReconciliationScope> for attention_dsl::AttentionReconciliationScope {
    fn from(scope: AttentionReconciliationScope) -> Self {
        match scope {
            AttentionReconciliationScope::NamedRecord => Self::NamedRecord,
            AttentionReconciliationScope::RecordsBehindTheBoundary => {
                Self::RecordsBehindTheBoundary
            }
        }
    }
}

/// One record that awaits a reconciliation, as one snapshot of the ledger
/// read it: what a reconciliation of it names (the binding's revision, the
/// item's revision as the fence, the record's start count), and why it
/// awaits, in the ledger's own words (the record's value and epoch beside
/// the ledger's epoch, and the machine's weighing verdict for it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttentionRecordAwaitingReconciliation {
    pub binding_id: WorkAttentionBindingId,
    /// The binding's revision.
    pub binding_revision: u64,
    /// The binding's status.
    pub binding_status: WorkAttentionStatus,
    pub item_id: WorkItemId,
    /// The item's revision as the snapshot read it: the fence.
    pub item_revision: u64,
    /// The record's start count.
    pub starts: u64,
    /// The record's value.
    pub record: AttentionWeighingRecordValue,
    /// The ledger epoch the record's row was last written in.
    pub record_epoch: u64,
    /// The ledger's epoch.
    pub ledger_epoch: u64,
    /// The machine's weighing verdict for the record.
    pub verdict: AttentionWeighingVerdictValue,
}

/// One realm and namespace of the ledger with its rows, as the ledger
/// counts them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttentionLedgerNamespaceRows {
    pub realm_id: String,
    pub namespace: WorkNamespace,
    /// The ledger's rows in the realm and namespace.
    pub rows: u64,
    /// The rows no reconciliation can take: the binding or its item is
    /// gone, or the row names another item or target than its binding's.
    /// They are in no list of records that await a reconciliation.
    pub unreachable_rows: u64,
}

/// What became of one record in a run over the records that await a
/// reconciliation behind the boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AttentionAwaitingRecordOutcome {
    /// The record was reconciled; `record` is the record after.
    Reconciled { record: AttentionReconciledRecord },
    /// The ledger refused this record's act. Nothing was written for it.
    Refused {
        refusal: AttentionReconciliationRefusal,
    },
    /// The run stopped before this record: nothing was asked for it.
    NotAttempted,
}

/// The operator's statement of one reconciliation: which attempt of the
/// binding it names, what it read, and who reconciles and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionOperatorReconciliation {
    /// What the act reaches for: a record the operator names and judges,
    /// or one of the records a ledger left behind a boundary.
    pub scope: AttentionReconciliationScope,
    /// The binding's revision as the operator read it.
    pub binding_revision: u64,
    /// The item's revision as the operator read it: the fence. The store
    /// reads the item's revision itself and the machine compares the two.
    pub item_revision: u64,
    /// The start count of the attempt the operator names: the record's
    /// `starts` as the operator read it.
    pub starts: u64,
    /// Who reconciles. Kept in the receipt the store writes.
    pub principal: String,
    /// Why. Kept in the receipt the store writes.
    pub reason: String,
}

/// The record a reconciliation left, as the store answered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AttentionReconciledRecord {
    /// The record's value after the act.
    pub record: AttentionWeighingRecordValue,
    /// The item revision the record stands at.
    pub item_revision: u64,
    /// The turn starts committed for the binding: the act keeps the count.
    pub starts: u64,
}

/// How `WorkAttentionLifecycleMachine` refused the reconciliation. The
/// machine names no guard: a refusal on state says only that the act is not
/// one the record takes as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionMachineRefusal {
    /// The reconciliation arm exists for the binding's phase and its guards
    /// answered no. One of these holds: the record is not one a
    /// reconciliation takes (it has no record, or it is carried by the
    /// ledger's evidence and is neither started nor unresolved); the binding
    /// revision, the item revision or the start count named is not the one
    /// the store reads; the row names another item or target than its
    /// binding's; the record is started in the ledger's current epoch and
    /// the act reaches for the records behind a boundary; or the host's
    /// continuity witness does not carry the ledger (it opens by a declared
    /// restore only).
    GuardRejected,
    /// No reconciliation arm is declared for the binding's phase.
    NoMatchingTransition,
    /// A guard read state the stored binding does not hold.
    AbsentMapKey,
    /// The stored binding's state is not one the machine recovers from.
    RecoveredStateInvariantRejected,
}

impl AttentionMachineRefusal {
    // Read only by the durable store's refusals, which a wasm32 build does
    // not hold.
    #[cfg(not(target_arch = "wasm32"))]
    fn of(refusal: &attention_dsl::WorkAttentionLifecycleMachineTransitionError) -> Self {
        use attention_dsl::WorkAttentionLifecycleMachineTransitionError as Refusal;
        match refusal {
            Refusal::GuardRejected { .. } => Self::GuardRejected,
            Refusal::NoMatchingTransition { .. } => Self::NoMatchingTransition,
            Refusal::AbsentMapKey { .. } => Self::AbsentMapKey,
            Refusal::RecoveredStateInvariantRejected { .. } => {
                Self::RecoveredStateInvariantRejected
            }
        }
    }

    /// The refusal's kind, as a stable name.
    pub fn kind(self) -> &'static str {
        match self {
            Self::GuardRejected => "guard_rejected",
            Self::NoMatchingTransition => "no_matching_transition",
            Self::AbsentMapKey => "absent_map_key",
            Self::RecoveredStateInvariantRejected => "recovered_state_invariant_rejected",
        }
    }
}

/// Why nothing was reconciled. Each kind is the store's or the machine's own
/// answer, and nothing was written, with one exception: `CommitNotKnown`
/// says that whether the act was written is not known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionReconciliationRefusal {
    /// The store has no weighing ledger: there is no record to reconcile.
    NoLedger,
    /// The file has a weighing ledger of a version this binary does not
    /// know. This binary neither reads nor writes it.
    UnknownLedgerVersion { version: i64 },
    /// The file has a weighing ledger of an earlier version. This binary
    /// migrates it when a host creates or starts its ledger, and until
    /// then neither reads nor writes it. An operator's handle never
    /// migrates: the host is started under this binary once first.
    EarlierLedgerVersion { version: i64 },
    /// No attention binding of that id in that realm and namespace.
    BindingNotFound,
    /// The binding's item is not in the store.
    ItemNotFound,
    /// The binding's row cannot be read as a record this binary knows.
    UnreadableRow { detail: String },
    /// The row was written by another writer since it was read.
    StaleRow,
    /// The store refused the act before the machine was asked: an act with
    /// no principal or no reason would leave a receipt that names nobody.
    InvalidInput { detail: String },
    /// The machine refused the act.
    MachineRefused { refusal: AttentionMachineRefusal },
    /// The ledger has a continuity witness enrolled and this store handle
    /// holds none: the act is the witness holder's.
    WitnessNotHeld,
    /// The host's continuity witness does not carry the ledger. Such a
    /// ledger takes no resolution: it opens by a declared restore only,
    /// made with the witness; the reconciliations come after it.
    ContinuityNotCarried,
    /// The store was written past the ledger by a writer that knows no
    /// ledger (an earlier build, or a store object that holds no witness).
    /// Such a ledger lists no record and takes no resolution, the
    /// acknowledgment of an incomplete end among them: it opens by a
    /// declared restore only; the reconciliations come after it.
    StoreWrittenPastTheLedger,
    /// A read of the ledger's records was asked while the host's continuity
    /// witness holds a resolution it was told of and has not counted yet.
    /// Not settled yet, and not closed: no record is listed, and the same
    /// read may be asked again after an act that settles it (a
    /// reconciliation of a named record is one, the host's next start
    /// another). A read never settles it.
    AnnouncementOutstanding,
    /// The acknowledgment of an incomplete end was asked while a later
    /// start of the binding is outstanding, the start counted
    /// `outstanding_starts`. Nothing was written. That start's own end or
    /// its ordinary reconciliation comes first; the acknowledgment is
    /// taken after it.
    AcknowledgmentAwaitsALaterStart { outstanding_starts: u64 },
    /// The continuity witness could not make the act's announcement
    /// durable, or could not be bound. Nothing was written for the act; a
    /// run that makes several stops here.
    ContinuityWitness { detail: String },
    /// The commit call of the act's transaction failed, and whether the act
    /// was written is NOT known. This is not a refusal that wrote nothing:
    /// the record is read again before anything else. Nothing here retries
    /// the act. `detail` is the engine's text, for a log.
    CommitNotKnown { detail: String },
    /// The store file could not be opened for the act.
    StoreUnavailable { reason: String },
    /// The store failed.
    Store { detail: String },
}

impl AttentionReconciliationRefusal {
    /// The refusal's kind, as a stable name: the `kind` of its wire form.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NoLedger => "no_ledger",
            Self::UnknownLedgerVersion { .. } => "unknown_ledger_version",
            Self::EarlierLedgerVersion { .. } => "earlier_ledger_version",
            Self::BindingNotFound => "binding_not_found",
            Self::ItemNotFound => "item_not_found",
            Self::UnreadableRow { .. } => "unreadable_row",
            Self::StaleRow => "stale_row",
            Self::InvalidInput { .. } => "invalid_input",
            Self::MachineRefused { .. } => "machine_refused",
            Self::WitnessNotHeld => "witness_not_held",
            Self::ContinuityNotCarried => "continuity_not_carried",
            Self::StoreWrittenPastTheLedger => "store_written_past_the_ledger",
            Self::AnnouncementOutstanding => "announcement_outstanding",
            Self::AcknowledgmentAwaitsALaterStart { .. } => "acknowledgment_awaits_a_later_start",
            Self::ContinuityWitness { .. } => "continuity_witness",
            Self::CommitNotKnown { .. } => "commit_not_known",
            Self::StoreUnavailable { .. } => "store_unavailable",
            Self::Store { .. } => "store",
        }
    }
}

impl std::fmt::Display for AttentionReconciliationRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLedger => f.write_str("the store has no attention weighing ledger"),
            Self::UnknownLedgerVersion { version } => write!(
                f,
                "the store's attention weighing ledger is of version {version}, which this \
                 binary does not know"
            ),
            Self::EarlierLedgerVersion { version } => write!(
                f,
                "the store's attention weighing ledger is of the earlier version {version}: \
                 this binary migrates it when the host starts, and reads and writes \
                 nothing of it until then; start the host under this binary once, then \
                 run this again"
            ),
            Self::BindingNotFound => {
                f.write_str("no attention binding of that id in that realm and namespace")
            }
            Self::ItemNotFound => f.write_str("the binding's item is not in the store"),
            Self::UnreadableRow { detail } => {
                write!(f, "the binding's weighing row cannot be read: {detail}")
            }
            Self::StaleRow => f.write_str("the row was written by another writer; read it again"),
            Self::InvalidInput { detail } => write!(f, "the act was refused: {detail}"),
            Self::MachineRefused { refusal } => match refusal {
                AttentionMachineRefusal::GuardRejected => f.write_str(
                    "the machine refused the reconciliation: the record is not one a \
                     reconciliation takes as it stands, or the binding revision, the item \
                     revision or the start count named is not the one the store holds, or the \
                     row names another item or target than its binding's, or the host's \
                     continuity witness does not carry the ledger (declare the restore \
                     first)",
                ),
                other => write!(
                    f,
                    "the machine refused the reconciliation ({})",
                    other.kind()
                ),
            },
            Self::WitnessNotHeld => f.write_str(
                "the ledger has a continuity witness enrolled and this store handle holds \
                 none: name the witness directory",
            ),
            Self::ContinuityNotCarried => f.write_str(
                "the host's continuity witness does not carry the ledger: declare the \
                 restore with the witness first, then reconcile",
            ),
            Self::StoreWrittenPastTheLedger => f.write_str(
                "the store was written past the ledger by a writer that knows no ledger \
                 (an earlier build, or a store object that holds no witness): declare the \
                 restore with the witness first, then reconcile",
            ),
            Self::AnnouncementOutstanding => f.write_str(
                "the host's continuity witness holds a resolution it was told of and has \
                 not counted yet: no record is listed until an act settles it (the \
                 reconciliation of a named record, or the host's next start); ask again \
                 after one",
            ),
            Self::AcknowledgmentAwaitsALaterStart { outstanding_starts } => write!(
                f,
                "a later start of the binding is outstanding (the start counted \
                 {outstanding_starts}): its own end or its ordinary reconciliation comes \
                 first, the acknowledgment of the incomplete end after it; nothing was \
                 written"
            ),
            Self::ContinuityWitness { detail } => {
                write!(f, "the continuity witness refused: {detail}")
            }
            Self::CommitNotKnown { detail } => write!(
                f,
                "whether the act was written is not known: the store's commit call failed \
                 ({detail}); read the record again"
            ),
            Self::StoreUnavailable { reason } => write!(f, "the store is unavailable: {reason}"),
            Self::Store { detail } => write!(f, "the store failed: {detail}"),
        }
    }
}

impl std::error::Error for AttentionReconciliationRefusal {}

#[cfg(not(target_arch = "wasm32"))]
impl AttentionReconciliationRefusal {
    /// The ledger's refusal, by its variant. No text is read.
    fn of(error: AttentionLedgerError) -> Self {
        match error {
            AttentionLedgerError::NoLedger => Self::NoLedger,
            AttentionLedgerError::UnknownLedgerVersion { version } => {
                Self::UnknownLedgerVersion { version }
            }
            AttentionLedgerError::EarlierLedgerVersion { version } => {
                Self::EarlierLedgerVersion { version }
            }
            AttentionLedgerError::AcknowledgmentAwaitsALaterStart { outstanding_starts } => {
                Self::AcknowledgmentAwaitsALaterStart { outstanding_starts }
            }
            AttentionLedgerError::UnreadableRow { detail, .. } => Self::UnreadableRow { detail },
            AttentionLedgerError::StaleRow { .. } => Self::StaleRow,
            AttentionLedgerError::Refused { refusal, .. } => Self::MachineRefused {
                refusal: AttentionMachineRefusal::of(&refusal),
            },
            AttentionLedgerError::WitnessNotHeld => Self::WitnessNotHeld,
            AttentionLedgerError::ContinuityNotCarried => Self::ContinuityNotCarried,
            AttentionLedgerError::StoreWrittenPastTheLedger => Self::StoreWrittenPastTheLedger,
            AttentionLedgerError::AnnouncementOutstanding => Self::AnnouncementOutstanding,
            AttentionLedgerError::ContinuityWitness { detail } => {
                Self::ContinuityWitness { detail }
            }
            AttentionLedgerError::CommitNotKnown { detail } => Self::CommitNotKnown { detail },
            AttentionLedgerError::Store(error) => Self::of_store(*error),
        }
    }

    fn of_store(error: WorkGraphError) -> Self {
        match error {
            WorkGraphError::AttentionNotFound { .. } => Self::BindingNotFound,
            WorkGraphError::NotFound { .. } => Self::ItemNotFound,
            WorkGraphError::InvalidInput(detail) => Self::InvalidInput { detail },
            WorkGraphError::BackingStoreUnavailable { reason, .. } => {
                Self::StoreUnavailable { reason }
            }
            other => Self::Store {
                detail: other.to_string(),
            },
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl SqliteWorkGraphStore {
    /// A handle on a store file that already exists, for an operator's
    /// offline command. Unlike [`Self::open`] it creates no file and applies
    /// no migration, now or later: every operation through the handle
    /// requires the file at the WorkGraph schema this binary writes and
    /// answers a typed error otherwise. A path that is not a file is refused
    /// here.
    pub fn open_existing(path: impl Into<PathBuf>) -> Result<Self, WorkGraphError> {
        let path = path.into();
        if !path.is_file() {
            return Err(WorkGraphError::BackingStoreUnavailable {
                backend: "sqlite".to_string(),
                reason: "there is no store file".to_string(),
            });
        }
        // An operator's handle is the store itself: no caller's view, a
        // witness cell of its own that nothing else shares, built for no
        // host, and lent no timer.
        Ok(Self {
            path,
            register_writer: Default::default(),
            attention_continuity_witness: std::sync::Arc::new(std::sync::OnceLock::new()),
            built_for_an_opted_in_host: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                false,
            )),
            wait_timer: crate::wait_host::WorkWaitTimerSlot::new(),
            actor: None,
            snapshot_decodes: Default::default(),
            slow_calls: std::sync::Arc::new(super::slow_call::SlowCallNotices::new()),
        })
    }

    /// The host operator's reconciliation of one binding's weighing record.
    ///
    /// The act is handed to the store's reconciliation with the host's grant
    /// and at the store's clock: one transaction reads the binding, its item,
    /// its ledger row and the ledger's head, asks the machine, and writes the
    /// record and a receipt (who, why, which attempt, from which value) or
    /// nothing. The machine accepts it for a record at "started" or
    /// "unresolved", for a record of an older ledger epoch and for a record
    /// ahead of its item, when the binding revision, the item revision and
    /// the start count named are the ones the store reads. It leaves the
    /// record baselined at the item's revision, its count kept: nothing is
    /// owed for that revision, and a turn is owed again only once the item
    /// has moved. The same act a second time is refused.
    pub fn reconcile_attention_ledger_record(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        act: &AttentionOperatorReconciliation,
    ) -> Result<AttentionReconciledRecord, AttentionReconciliationRefusal> {
        let reconciliation = AttentionReconciliation {
            expected_binding_revision: act.binding_revision,
            fenced_item_revision: act.item_revision,
            offered_starts: act.starts,
            grant: attention_dsl::AttentionReconciliationGrant::HostOperator,
            scope: act.scope.into(),
            // The ordinary reconciliation. It acknowledges no incomplete end:
            // that is a separate, explicit word of the operator's.
            acknowledges_incomplete_end: false,
            principal: act.principal.clone(),
            reason: act.reason.clone(),
        };
        self.reconcile_attention_weighing_at(
            realm_id,
            namespace,
            binding_id,
            &reconciliation,
            Utc::now(),
        )
        .map(|reconciled| AttentionReconciledRecord {
            record: reconciled.record.into(),
            item_revision: reconciled.weighed_item_revision,
            starts: reconciled.starts,
        })
        .map_err(AttentionReconciliationRefusal::of)
    }

    /// The records of a realm and namespace that await a reconciliation
    /// under `scope`, as the ledger itself reads them, in the order of
    /// their binding ids.
    ///
    /// One snapshot, writing nothing. A record is in the list exactly when
    /// the machine's own reconciliation arm takes a dry run of it under
    /// that scope, with the values the entry carries: nothing here, and
    /// nothing in a caller, says which records qualify. A row whose
    /// binding or item is gone is in no list (see
    /// [`Self::attention_ledger_namespace_rows`]). Before any record the
    /// read refuses typed: a store without a ledger, a handle without the
    /// witness of an enrolled ledger, and a ledger the witness does not
    /// carry.
    pub fn attention_ledger_records_awaiting_reconciliation(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        scope: AttentionReconciliationScope,
    ) -> Result<Vec<AttentionRecordAwaitingReconciliation>, AttentionReconciliationRefusal> {
        self.attention_records_awaiting_reconciliation_at(
            realm_id,
            namespace,
            scope.into(),
            Utc::now(),
        )
        .map(|records| {
            records
                .into_iter()
                .map(|record| AttentionRecordAwaitingReconciliation {
                    binding_id: record.binding_id,
                    binding_revision: record.binding_revision,
                    binding_status: record.binding_status,
                    item_id: record.item_id,
                    item_revision: record.item_revision,
                    starts: record.starts,
                    record: record.record.into(),
                    record_epoch: record.record_epoch,
                    ledger_epoch: record.ledger_epoch,
                    verdict: record.verdict.into(),
                })
                .collect()
        })
        .map_err(AttentionReconciliationRefusal::of)
    }

    /// The ledger's realms and namespaces with their row counts, in the
    /// order of realm and namespace. It refuses before any row exactly as
    /// [`Self::attention_ledger_records_awaiting_reconciliation`] does, so
    /// it also answers, for a host about to reconcile, whether the ledger
    /// takes a resolution through this handle at all.
    pub fn attention_ledger_namespace_rows(
        &self,
    ) -> Result<Vec<AttentionLedgerNamespaceRows>, AttentionReconciliationRefusal> {
        self.attention_ledger_namespaces()
            .map(|namespaces| {
                namespaces
                    .into_iter()
                    .map(|listed| AttentionLedgerNamespaceRows {
                        realm_id: listed.realm_id,
                        namespace: listed.namespace,
                        rows: listed.rows,
                        unreachable_rows: listed.unreachable_rows,
                    })
                    .collect()
            })
            .map_err(AttentionReconciliationRefusal::of)
    }

    /// Reconcile each of `records`, as
    /// [`Self::attention_ledger_records_awaiting_reconciliation`] listed
    /// them behind the boundary, by an act of its own. One outcome per
    /// record, in the order given.
    ///
    /// Each act is a single reconciliation with the scope
    /// `RecordsBehindTheBoundary`, fenced by the values its own entry
    /// carries (the binding's revision, the item's revision, the record's
    /// start count) and attributed to `principal` and `reason`; each
    /// leaves its own receipt. There is no act over several records. A
    /// record whose entry no longer names what the store holds (its item
    /// moved since the list was read) is refused by the machine, stays as
    /// it was and is not tried again; the records after it go on.
    ///
    /// The run stops at the first act the continuity witness refuses
    /// (`continuity_witness`): the witness could not make that
    /// resolution's announcement durable, and going on would ask it again
    /// for every record. The records after it are `NotAttempted`.
    pub fn reconcile_attention_ledger_records_behind_the_boundary(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        records: &[AttentionRecordAwaitingReconciliation],
        principal: &str,
        reason: &str,
    ) -> Vec<AttentionAwaitingRecordOutcome> {
        let mut outcomes = Vec::with_capacity(records.len());
        let mut stopped = false;
        for record in records {
            if stopped {
                outcomes.push(AttentionAwaitingRecordOutcome::NotAttempted);
                continue;
            }
            let act = AttentionOperatorReconciliation {
                scope: AttentionReconciliationScope::RecordsBehindTheBoundary,
                binding_revision: record.binding_revision,
                item_revision: record.item_revision,
                starts: record.starts,
                principal: principal.to_string(),
                reason: reason.to_string(),
            };
            outcomes.push(
                match self.reconcile_attention_ledger_record(
                    realm_id,
                    namespace,
                    &record.binding_id,
                    &act,
                ) {
                    Ok(record) => AttentionAwaitingRecordOutcome::Reconciled { record },
                    Err(refusal) => {
                        stopped = matches!(
                            refusal,
                            AttentionReconciliationRefusal::ContinuityWitness { .. }
                        );
                        AttentionAwaitingRecordOutcome::Refused { refusal }
                    }
                },
            );
        }
        outcomes
    }
}

impl crate::WorkGraphService {
    /// A host operator's reconciliation of one binding's weighing record in
    /// this service's realm and default namespace, through the store the
    /// service was built over: the online form, for a host whose runtime
    /// has the store open and holds its continuity witness. The statement
    /// goes to the store as it is given
    /// (`WorkGraphStore::reconcile_attention_ledger_record_for_host`); a
    /// store with no durable ledger of its own answers `no_ledger`. As with
    /// the store's entry, the call carries the host's grant, and what makes
    /// a caller the host's operator is the host's to establish before it
    /// calls.
    pub async fn reconcile_attention_ledger_record(
        &self,
        binding_id: &WorkAttentionBindingId,
        act: &AttentionOperatorReconciliation,
    ) -> Result<AttentionReconciledRecord, AttentionReconciliationRefusal> {
        self.store()
            .reconcile_attention_ledger_record_for_host(
                self.default_realm_id(),
                self.default_namespace(),
                binding_id,
                act,
            )
            .await
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use chrono::Utc;

    use super::super::attention_weighing::{
        AttentionLedgerCreation, AttentionReconciliationReceipt, AttentionWriteAttribution,
    };
    use super::super::{AttentionTurnStartDecision, AttentionTurnStartOffer, KeptWitness};
    use super::{
        AttentionAwaitingRecordOutcome, AttentionLedgerNamespaceRows, AttentionMachineRefusal,
        AttentionOperatorReconciliation, AttentionReconciledRecord, AttentionReconciliationRefusal,
        AttentionReconciliationScope, attention_dsl,
    };
    use crate::{
        AttentionDelegatedAuthority, AttentionLedgerEvidence, AttentionLedgerHost,
        AttentionLedgerHostStartOutcome, AttentionLedgerOptIn, AttentionProjectionPolicy,
        AttentionWeighingRecordValue, AttentionWeighingVerdictValue, AttentionWeighingView,
        BreakGlassAttentionReassignRequest, GoalAttentionTarget, GoalCreateRequest,
        MemoryWorkGraphStore, SqliteWorkGraphStore, UpdateWorkItemRequest, WorkAttentionBinding,
        WorkAttentionMode, WorkCompletionPolicy, WorkGraphError, WorkGraphService, WorkGraphStore,
        WorkItem, WorkNamespace,
    };

    const REALM: &str = "realm";

    /// A WorkGraph file in a temporary directory, the host's store over it
    /// and a service scoped to one realm, with the continuity witness the
    /// row keeps in memory, outside the file's directory.
    struct Scene {
        dir: tempfile::TempDir,
        store: Arc<SqliteWorkGraphStore>,
        service: WorkGraphService,
        witness: Arc<KeptWitness>,
    }

    impl Scene {
        fn path(dir: &tempfile::TempDir) -> std::path::PathBuf {
            dir.path().join("workgraph.sqlite3")
        }

        /// A new file with no ledger. With `held` the host's store holds the
        /// witness.
        fn bare(held: bool) -> Self {
            let dir = tempfile::tempdir().expect("temporary directory");
            let store = Arc::new(SqliteWorkGraphStore::open(Self::path(&dir)).expect("open"));
            let witness = Arc::new(KeptWitness::default());
            if held {
                store
                    .hold_attention_continuity_witness(witness.clone())
                    .expect("the store takes its witness");
            }
            let service =
                WorkGraphService::with_scope(store.clone(), REALM, WorkNamespace::default());
            Self {
                dir,
                store,
                service,
                witness,
            }
        }

        /// A new file whose ledger was created by a host that holds the
        /// witness: the witness is enrolled and carries the ledger.
        fn enrolled() -> Self {
            let scene = Self::bare(true);
            assert_eq!(
                scene
                    .store
                    .ensure_attention_weighing_ledger()
                    .expect("the ledger"),
                AttentionLedgerCreation::CreatedEnrolled
            );
            scene
        }

        /// The operator's handle on the same file, opened as an offline
        /// command opens it, holding the witness.
        fn operator(&self) -> SqliteWorkGraphStore {
            let operator = self.operator_without_the_witness();
            operator
                .hold_attention_continuity_witness(self.witness.clone())
                .expect("the handle takes the witness");
            operator
        }

        /// The operator's handle on the same file, holding no witness.
        fn operator_without_the_witness(&self) -> SqliteWorkGraphStore {
            SqliteWorkGraphStore::open_existing(Self::path(&self.dir)).expect("the existing file")
        }

        /// The start step of a host that opted in and names no witness
        /// directory, through the service: the store gives itself its
        /// ledger with the witness it holds at that moment, or with none,
        /// and records every binding that is older than the ledger.
        async fn host_start(&self) {
            let outcome = self
                .service
                .clone()
                .with_attention_ledger_host(AttentionLedgerHost::new(AttentionLedgerOptIn::OptedIn))
                .run_attention_ledger_host_start()
                .await
                .expect("the host start step");
            assert!(
                !matches!(outcome, AttentionLedgerHostStartOutcome::NotTaken),
                "the durable store takes the host's start: {outcome:?}"
            );
        }

        async fn goal(&self, title: &str) -> (WorkItem, WorkAttentionBinding) {
            let goal = self
                .service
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
                    title: title.to_string(),
                    description: None,
                    target: session_target(),
                    mode: WorkAttentionMode::Pursue,
                    completion_policy: WorkCompletionPolicy::SelfAttest,
                    delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                    projection_policy: AttentionProjectionPolicy::default(),
                })
                .await
                .expect("create goal");
            (goal.item, goal.attention)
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
                    external_refs: Vec::new(),
                })
                .await
                .expect("update")
        }

        /// Mark the record and offer a start under its count, with the
        /// host's switch on.
        fn mark_and_decide(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
        ) -> AttentionTurnStartDecision {
            let marked = self
                .store
                .mark_attention_unweighed_at(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    binding.machine_state.revision,
                    AttentionWriteAttribution::NotStated,
                    Utc::now(),
                )
                .expect("mark");
            self.store
                .decide_attention_turn_start_at(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    AttentionTurnStartOffer {
                        expected_binding_revision: binding.machine_state.revision,
                        projected_item_revision: item.revision,
                        offered_starts: marked.starts,
                        handover_target: "the member's session".to_string(),
                        turn_starts_enabled: true,
                    },
                    Utc::now(),
                )
                .expect("decision")
        }

        /// Bring the binding to "started": the item moves, the record is
        /// marked and the turn starts. Returns the item as it stands.
        async fn start_a_turn(&self, binding: &WorkAttentionBinding, item: &WorkItem) -> WorkItem {
            let item = self.move_item(item).await;
            assert!(matches!(
                self.mark_and_decide(binding, &item),
                AttentionTurnStartDecision::Started { .. }
            ));
            item
        }

        /// Replace `binding` by a new one for another target: the replaced
        /// binding and its replacement.
        async fn reassign(
            &self,
            binding: &WorkAttentionBinding,
        ) -> (WorkAttentionBinding, WorkAttentionBinding) {
            let reassigned = self
                .service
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

        /// What the read shows for the binding.
        async fn view(&self, binding: &WorkAttentionBinding) -> AttentionWeighingView {
            self.store
                .read_attention_weighing(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    true,
                )
                .await
                .expect("the read")
                .ledger
        }

        fn receipts(&self) -> Vec<AttentionReconciliationReceipt> {
            self.store
                .attention_reconciliations()
                .expect("the receipts' read")
        }
    }

    fn session_target() -> GoalAttentionTarget {
        GoalAttentionTarget::Session {
            session_id: meerkat_core::SessionId::new(),
        }
    }

    /// The statement an operator makes after reading `binding`, `item` and
    /// the record's count, naming that one record.
    fn statement(
        binding: &WorkAttentionBinding,
        item: &WorkItem,
        starts: u64,
    ) -> AttentionOperatorReconciliation {
        AttentionOperatorReconciliation {
            scope: AttentionReconciliationScope::NamedRecord,
            binding_revision: binding.machine_state.revision,
            item_revision: item.revision,
            starts,
            principal: "operator@host".to_string(),
            reason: "the turn's host process was lost".to_string(),
        }
    }

    fn reconcile(
        store: &SqliteWorkGraphStore,
        binding: &WorkAttentionBinding,
        act: &AttentionOperatorReconciliation,
    ) -> Result<AttentionReconciledRecord, AttentionReconciliationRefusal> {
        store.reconcile_attention_ledger_record(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
            act,
        )
    }

    /// The ids the read lists under `scope`, in its order.
    fn awaiting(store: &SqliteWorkGraphStore, scope: AttentionReconciliationScope) -> Vec<String> {
        store
            .attention_ledger_records_awaiting_reconciliation(
                REALM,
                &WorkNamespace::default(),
                scope,
            )
            .expect("the read of the records that await a reconciliation")
            .into_iter()
            .map(|record| record.binding_id.as_str().to_string())
            .collect()
    }

    fn sorted(bindings: &[&WorkAttentionBinding]) -> Vec<String> {
        let mut ids = bindings
            .iter()
            .map(|binding| binding.binding_id.as_str().to_string())
            .collect::<Vec<_>>();
        ids.sort();
        ids
    }

    fn record_of(view: &AttentionWeighingView) -> (AttentionWeighingRecordValue, u64, u64) {
        match view {
            AttentionWeighingView::Row {
                record,
                starts,
                item_revision,
                ..
            } => (*record, *starts, *item_revision),
            other => panic!("the binding has no readable row: {other:?}"),
        }
    }

    fn verdict_of(view: &AttentionWeighingView) -> AttentionWeighingVerdictValue {
        match view {
            AttentionWeighingView::Row { verdict, .. } => *verdict,
            other => panic!("the binding has no readable row: {other:?}"),
        }
    }

    const GUARD_REJECTED: AttentionReconciliationRefusal =
        AttentionReconciliationRefusal::MachineRefused {
            refusal: AttentionMachineRefusal::GuardRejected,
        };

    /// A HOST WITH ITS STORE OPEN RECONCILES THROUGH ITS SERVICE. The
    /// service's entry hands the statement to the store the service was
    /// built over, in the service's realm and default namespace: the
    /// handle the host opened, which holds the witness. A started record
    /// is reconciled once, with one receipt, and the same statement again
    /// is the machine's refusal, as through the store's own entry. A
    /// service over a store with no durable ledger of its own answers
    /// `no_ledger`.
    #[tokio::test]
    async fn a_host_reconciles_through_its_service_on_the_store_it_opened() {
        let scene = Scene::enrolled();
        let (item, binding) = scene.goal("started, and never completed").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let act = statement(&binding, &item, 1);

        let reconciled = scene
            .service
            .reconcile_attention_ledger_record(&binding.binding_id, &act)
            .await
            .expect("the host's service reconciles the started record");
        assert_eq!(
            reconciled,
            AttentionReconciledRecord {
                record: AttentionWeighingRecordValue::Baselined,
                item_revision: item.revision,
                starts: 1,
            }
        );
        assert_eq!(
            record_of(&scene.view(&binding).await),
            (AttentionWeighingRecordValue::Baselined, 1, item.revision)
        );
        assert_eq!(scene.receipts().len(), 1);

        let again = scene
            .service
            .reconcile_attention_ledger_record(&binding.binding_id, &act)
            .await
            .expect_err("the same statement again");
        assert_eq!(again, GUARD_REJECTED);
        assert_eq!(scene.receipts().len(), 1);

        let without_a_ledger = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            REALM,
            WorkNamespace::default(),
        );
        let refused = without_a_ledger
            .reconcile_attention_ledger_record(&binding.binding_id, &act)
            .await
            .expect_err("a store that keeps no durable ledger");
        assert_eq!(refused, AttentionReconciliationRefusal::NoLedger);
        assert_eq!(refused.kind(), "no_ledger");
    }

    /// A STARTED RECORD IS RECONCILED THROUGH THE HOST'S ENTRY, ONCE. The
    /// operator's handle on the existing file, holding the witness, takes a
    /// record at "started" to baselined at the item's revision with its
    /// count kept and leaves one receipt naming the operator, the reason,
    /// the attempt and the value it was taken from. The act is announced to
    /// the witness and counted by it. The same act again is refused by the
    /// machine and leaves no second receipt. The binding is weighed again as
    /// the machine says: nothing is owed at the reconciled revision, and
    /// once the item has moved the next start is made under the next count.
    #[tokio::test]
    async fn a_started_record_is_reconciled_through_the_host_entry_once() {
        let scene = Scene::enrolled();
        let (item, binding) = scene.goal("started, and never completed").await;
        let item = scene.start_a_turn(&binding, &item).await;
        assert_eq!(
            record_of(&scene.view(&binding).await),
            (AttentionWeighingRecordValue::Started, 1, item.revision)
        );
        let resolutions_before = scene.witness.counts().1;

        let operator = scene.operator();
        let act = statement(&binding, &item, 1);
        let before_the_act = Utc::now();
        let reconciled = reconcile(&operator, &binding, &act).expect("the reconciliation");
        let after_the_act = Utc::now();
        assert_eq!(
            reconciled,
            AttentionReconciledRecord {
                record: AttentionWeighingRecordValue::Baselined,
                item_revision: item.revision,
                starts: 1,
            }
        );
        assert_eq!(
            scene.witness.counts().1,
            resolutions_before + 1,
            "the witness counted the resolution: {}",
            scene.witness.calls()
        );
        let after = scene.view(&binding).await;
        assert_eq!(
            record_of(&after),
            (AttentionWeighingRecordValue::Baselined, 1, item.revision)
        );
        assert_eq!(verdict_of(&after), AttentionWeighingVerdictValue::UpToDate);
        let receipts = scene.receipts();
        assert_eq!(receipts.len(), 1, "{receipts:?}");
        // The receipt's time is the host's own clock reading at the act: the
        // door reads it, so the row holds it between two readings of its own.
        let at = receipts[0].at;
        assert!(
            before_the_act <= at && at <= after_the_act,
            "the receipt's time {at} is not between {before_the_act} and {after_the_act}"
        );
        assert_eq!(
            receipts,
            vec![AttentionReconciliationReceipt {
                binding_id: binding.binding_id.as_str().to_string(),
                item_id: item.id.as_str().to_string(),
                item_revision: item.revision,
                starts: 1,
                reconciled_from: attention_dsl::AttentionWeighingRecord::Started,
                // An ordinary reconciliation acknowledges no incomplete end
                // and keeps no marked revision owed.
                acknowledged_incomplete_end_starts: 0,
                kept_marked_item_revision: 0,
                principal: "operator@host".to_string(),
                reason: "the turn's host process was lost".to_string(),
                at,
            }]
        );

        let again = reconcile(&operator, &binding, &act).expect_err("the same act again");
        assert_eq!(again, GUARD_REJECTED);
        assert_eq!(again.kind(), "machine_refused");
        assert_eq!(record_of(&scene.view(&binding).await), record_of(&after));
        assert_eq!(scene.receipts().len(), 1);

        let moved = scene.move_item(&item).await;
        assert_eq!(
            scene.mark_and_decide(&binding, &moved),
            AttentionTurnStartDecision::Started { starts: 2 }
        );
    }

    /// A RESOLUTION IS THE WITNESS HOLDER'S. On an enrolled ledger a handle
    /// that holds no witness reconciles nothing and reads nothing: the
    /// reconciliation, the read of the records that await one and the
    /// listing of the namespaces each answer `witness_not_held`, the record
    /// and the receipts stand, and the witness is told nothing. The same
    /// statement through a handle that holds the witness is taken.
    #[tokio::test]
    async fn a_handle_without_the_witness_is_refused_typed_and_changes_nothing() {
        let scene = Scene::enrolled();
        let (item, binding) = scene.goal("the witness is elsewhere").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = record_of(&scene.view(&binding).await);
        let told = scene.witness.calls();
        let act = statement(&binding, &item, 1);

        let bare = scene.operator_without_the_witness();
        let refusal = reconcile(&bare, &binding, &act).expect_err("no witness on the handle");
        assert_eq!(refusal, AttentionReconciliationRefusal::WitnessNotHeld);
        assert_eq!(refusal.kind(), "witness_not_held");
        assert_eq!(
            bare.attention_ledger_records_awaiting_reconciliation(
                REALM,
                &WorkNamespace::default(),
                AttentionReconciliationScope::NamedRecord,
            ),
            Err(AttentionReconciliationRefusal::WitnessNotHeld)
        );
        assert_eq!(
            bare.attention_ledger_namespace_rows(),
            Err(AttentionReconciliationRefusal::WitnessNotHeld)
        );
        assert_eq!(record_of(&scene.view(&binding).await), started);
        assert!(scene.receipts().is_empty());
        assert_eq!(scene.witness.calls(), told, "the witness was told nothing");

        let reconciled = reconcile(&scene.operator(), &binding, &act).expect("with the witness");
        assert_eq!(reconciled.record, AttentionWeighingRecordValue::Baselined);
        assert_eq!(scene.receipts().len(), 1);
    }

    /// A WITNESS THAT CANNOT ANNOUNCE THE ACT LEAVES THE RECORD AS IT WAS.
    /// When the witness cannot make the reconciliation's announcement
    /// durable, the act answers `continuity_witness`, nothing is written,
    /// and the same act sent again is taken.
    #[tokio::test]
    async fn a_witness_that_cannot_announce_leaves_the_record_as_it_was() {
        let scene = Scene::enrolled();
        let (item, binding) = scene.goal("the announcement fails once").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = record_of(&scene.view(&binding).await);
        let operator = scene.operator();
        let act = statement(&binding, &item, 1);

        scene.witness.refuse_next("intend_resolution");
        let refusal = reconcile(&operator, &binding, &act).expect_err("the announcement failed");
        assert_eq!(refusal.kind(), "continuity_witness", "{refusal:?}");
        assert!(matches!(
            refusal,
            AttentionReconciliationRefusal::ContinuityWitness { .. }
        ));
        assert_eq!(record_of(&scene.view(&binding).await), started);
        assert!(scene.receipts().is_empty());

        let reconciled = reconcile(&operator, &binding, &act).expect("the same act again");
        assert_eq!(reconciled.record, AttentionWeighingRecordValue::Baselined);
        assert_eq!(scene.receipts().len(), 1);
    }

    /// A LEDGER THE WITNESS DOES NOT CARRY OPENS BY A DECLARED RESTORE ONLY,
    /// AND THEN EVERY RECORD AWAITS ITS RECONCILIATION. A ledger made on a
    /// handle that holds no witness is closed (an opted-in host does not
    /// start on such a handle, so the row makes it by the store's plain
    /// creation); a host that holds a witness starts beside it and records
    /// the binding that is older than the ledger. Through a handle
    /// that holds a witness, both reads answer `continuity_not_carried`
    /// before any record and a reconciliation is the machine's refusal;
    /// nothing is written. After the declared restore through that handle
    /// the witness carries the ledger: the read lists the record under both
    /// scopes, as unresolved and of an older epoch, the statement it names
    /// is taken, and the list is then empty.
    #[tokio::test]
    async fn a_ledger_that_is_not_carried_opens_by_a_declared_restore_only() {
        let scene = Scene::bare(false);
        let (item, binding) = scene.goal("older than the ledger").await;
        assert_eq!(
            scene
                .store
                .ensure_attention_weighing_ledger()
                .expect("the ledger, made on a handle with no witness"),
            AttentionLedgerCreation::CreatedClosed {
                witness_refusal: None
            }
        );
        {
            let host = Arc::new(scene.operator());
            let outcome =
                WorkGraphService::with_scope(host.clone(), REALM, WorkNamespace::default())
                    .with_attention_ledger_host(AttentionLedgerHost::new(
                        AttentionLedgerOptIn::OptedIn,
                    ))
                    .run_attention_ledger_host_start()
                    .await
                    .expect("a host that holds a witness starts beside the closed ledger");
            assert!(
                !matches!(outcome, AttentionLedgerHostStartOutcome::NotTaken),
                "the durable store takes the host's start: {outcome:?}"
            );
        }
        assert_eq!(
            record_of(&scene.view(&binding).await),
            (AttentionWeighingRecordValue::Unresolved, 0, 0)
        );

        let operator = scene.operator();
        let namespace = WorkNamespace::default();
        for scope in [
            AttentionReconciliationScope::NamedRecord,
            AttentionReconciliationScope::RecordsBehindTheBoundary,
        ] {
            let refusal = operator
                .attention_ledger_records_awaiting_reconciliation(REALM, &namespace, scope)
                .expect_err("the ledger is not carried");
            assert_eq!(
                refusal,
                AttentionReconciliationRefusal::ContinuityNotCarried
            );
            assert_eq!(refusal.kind(), "continuity_not_carried");
        }
        assert_eq!(
            operator.attention_ledger_namespace_rows(),
            Err(AttentionReconciliationRefusal::ContinuityNotCarried)
        );
        let act = AttentionOperatorReconciliation {
            scope: AttentionReconciliationScope::RecordsBehindTheBoundary,
            ..statement(&binding, &item, 0)
        };
        assert_eq!(reconcile(&operator, &binding, &act), Err(GUARD_REJECTED));
        assert_eq!(
            record_of(&scene.view(&binding).await),
            (AttentionWeighingRecordValue::Unresolved, 0, 0)
        );
        assert!(scene.receipts().is_empty());

        operator
            .declare_attention_ledger_restored()
            .expect("the declared restore")
            .expect("the file has a ledger");
        for scope in [
            AttentionReconciliationScope::NamedRecord,
            AttentionReconciliationScope::RecordsBehindTheBoundary,
        ] {
            let listed = operator
                .attention_ledger_records_awaiting_reconciliation(REALM, &namespace, scope)
                .expect("the read once the ledger is carried");
            assert_eq!(listed.len(), 1, "{listed:?}");
            let record = &listed[0];
            assert_eq!(record.binding_id, binding.binding_id);
            assert_eq!(record.binding_revision, binding.machine_state.revision);
            assert_eq!(record.item_id, item.id);
            assert_eq!(record.item_revision, item.revision);
            assert_eq!(record.starts, 0);
            assert_eq!(record.record, AttentionWeighingRecordValue::Unresolved);
            assert_eq!((record.record_epoch, record.ledger_epoch), (1, 2));
            assert_eq!(record.verdict, AttentionWeighingVerdictValue::Untrusted);
        }
        assert_eq!(
            operator.attention_ledger_namespace_rows(),
            Ok(vec![AttentionLedgerNamespaceRows {
                realm_id: REALM.to_string(),
                namespace: namespace.clone(),
                rows: 1,
                unreachable_rows: 0,
            }])
        );

        let reconciled = reconcile(&operator, &binding, &act).expect("the reconciliation");
        assert_eq!(
            reconciled,
            AttentionReconciledRecord {
                record: AttentionWeighingRecordValue::Baselined,
                item_revision: item.revision,
                starts: 0,
            }
        );
        let after = scene.view(&binding).await;
        assert!(matches!(
            after,
            AttentionWeighingView::Row {
                evidence: AttentionLedgerEvidence::Carried,
                ..
            }
        ));
        assert!(
            awaiting(
                &operator,
                AttentionReconciliationScope::RecordsBehindTheBoundary
            )
            .is_empty()
        );
        assert_eq!(scene.receipts().len(), 1);
    }

    /// THE RECORDS THAT AWAIT ARE THE LEDGER'S OWN LIST, AND A STANDING
    /// START IS NOT BEHIND THE BOUNDARY. A binding that replaced one whose
    /// record stands at "started" begins unresolved; another binding stands
    /// at "started" in the ledger's epoch; a third is baselined. Naming one
    /// record, the read lists the unresolved one and both started ones.
    /// Behind the boundary it lists the unresolved one only, and the machine
    /// refuses a statement that reaches for a standing start under that
    /// scope while it takes the same statement naming the record. Each
    /// listed entry is reconciled with the values the entry carries.
    #[tokio::test]
    async fn the_records_awaiting_are_the_ledgers_list_and_a_standing_start_is_not_behind_the_boundary()
     {
        let scene = Scene::enrolled();
        let (item, first) = scene.goal("replaced while started").await;
        scene.start_a_turn(&first, &item).await;
        let (replaced, replacement) = scene.reassign(&first).await;
        let (standing_item, standing) = scene.goal("started in the ledger's epoch").await;
        let standing_item = scene.start_a_turn(&standing, &standing_item).await;
        scene.goal("baselined, awaits nothing").await;
        let operator = scene.operator();
        let namespace = WorkNamespace::default();

        assert_eq!(
            awaiting(&operator, AttentionReconciliationScope::NamedRecord),
            sorted(&[&replaced, &replacement, &standing])
        );
        assert_eq!(
            awaiting(
                &operator,
                AttentionReconciliationScope::RecordsBehindTheBoundary
            ),
            sorted(&[&replacement])
        );

        let reaching = AttentionOperatorReconciliation {
            scope: AttentionReconciliationScope::RecordsBehindTheBoundary,
            ..statement(&standing, &standing_item, 1)
        };
        assert_eq!(
            reconcile(&operator, &standing, &reaching),
            Err(GUARD_REJECTED)
        );
        assert_eq!(
            record_of(&scene.view(&standing).await).0,
            AttentionWeighingRecordValue::Started
        );

        for record in operator
            .attention_ledger_records_awaiting_reconciliation(
                REALM,
                &namespace,
                AttentionReconciliationScope::RecordsBehindTheBoundary,
            )
            .expect("the read")
        {
            let reconciled = operator
                .reconcile_attention_ledger_record(
                    REALM,
                    &namespace,
                    &record.binding_id,
                    &AttentionOperatorReconciliation {
                        scope: AttentionReconciliationScope::RecordsBehindTheBoundary,
                        binding_revision: record.binding_revision,
                        item_revision: record.item_revision,
                        starts: record.starts,
                        principal: "operator@host".to_string(),
                        reason: "adopted after the host opted in".to_string(),
                    },
                )
                .expect("a listed record is reconciled as listed");
            assert_eq!(reconciled.record, AttentionWeighingRecordValue::Baselined);
        }
        assert!(
            awaiting(
                &operator,
                AttentionReconciliationScope::RecordsBehindTheBoundary
            )
            .is_empty()
        );

        let naming = statement(&standing, &standing_item, 1);
        let reconciled = reconcile(&operator, &standing, &naming).expect("the named start");
        assert_eq!(reconciled.record, AttentionWeighingRecordValue::Baselined);
        assert_eq!(
            awaiting(&operator, AttentionReconciliationScope::NamedRecord),
            sorted(&[&replaced])
        );
        assert_eq!(
            operator.attention_ledger_namespace_rows(),
            Ok(vec![AttentionLedgerNamespaceRows {
                realm_id: REALM.to_string(),
                namespace,
                rows: 4,
                unreachable_rows: 0,
            }])
        );
    }

    /// A RUN OVER THE RECORDS BEHIND THE BOUNDARY IS SINGLE FENCED ACTS, AND
    /// IT STOPS AT THE FIRST WITNESS ERROR. Three bindings are older than
    /// the ledger: the read lists the three. One item moves after the read:
    /// the run refuses that record by the machine, leaves it unresolved and
    /// reconciles the other two, each with a receipt of its own. A second
    /// read lists the moved record with its item's revision as it is now.
    /// When the witness cannot announce a resolution, the run stops at that
    /// record: it is refused `continuity_witness`, the records after it are
    /// not attempted, and nothing is written; the same run again is taken.
    #[tokio::test]
    async fn a_run_behind_the_boundary_is_single_fenced_acts_and_stops_at_a_witness_error() {
        let scene = Scene::bare(true);
        let mut older = Vec::new();
        for title in ["first", "second", "third", "fourth", "fifth"] {
            older.push(scene.goal(title).await);
        }
        scene.host_start().await;
        let operator = scene.operator();
        let namespace = WorkNamespace::default();
        let behind = AttentionReconciliationScope::RecordsBehindTheBoundary;
        let read = |store: &SqliteWorkGraphStore| {
            store
                .attention_ledger_records_awaiting_reconciliation(REALM, &namespace, behind)
                .expect("the read")
        };

        let listed = read(&operator);
        assert_eq!(listed.len(), 5);
        let moved_id = listed[1].binding_id.clone();
        let (moved_item, _) = older
            .iter()
            .find(|(_, binding)| binding.binding_id == moved_id)
            .expect("the second listed binding");
        let moved_item = scene.move_item(moved_item).await;

        let outcomes = operator.reconcile_attention_ledger_records_behind_the_boundary(
            REALM,
            &namespace,
            &listed[..3],
            "operator@host",
            "adopted after the host opted in",
        );
        assert_eq!(outcomes.len(), 3);
        assert!(matches!(
            outcomes[0],
            AttentionAwaitingRecordOutcome::Reconciled { .. }
        ));
        assert_eq!(
            outcomes[1],
            AttentionAwaitingRecordOutcome::Refused {
                refusal: GUARD_REJECTED
            },
            "the record whose item moved after the read"
        );
        assert!(matches!(
            outcomes[2],
            AttentionAwaitingRecordOutcome::Reconciled { .. }
        ));
        assert_eq!(
            scene.receipts().len(),
            2,
            "one receipt per reconciled record"
        );

        let left = read(&operator);
        assert_eq!(
            left.iter()
                .map(|record| record.binding_id.clone())
                .collect::<Vec<_>>(),
            vec![
                moved_id.clone(),
                listed[3].binding_id.clone(),
                listed[4].binding_id.clone()
            ]
        );
        assert_eq!(left[0].item_revision, moved_item.revision);
        assert_eq!(left[0].record, AttentionWeighingRecordValue::Unresolved);

        scene.witness.refuse_next("intend_resolution");
        let stopped = operator.reconcile_attention_ledger_records_behind_the_boundary(
            REALM,
            &namespace,
            &left,
            "operator@host",
            "adopted after the host opted in",
        );
        assert!(
            matches!(
                &stopped[0],
                AttentionAwaitingRecordOutcome::Refused {
                    refusal: AttentionReconciliationRefusal::ContinuityWitness { .. }
                }
            ),
            "{stopped:?}"
        );
        assert_eq!(
            stopped[1..],
            [
                AttentionAwaitingRecordOutcome::NotAttempted,
                AttentionAwaitingRecordOutcome::NotAttempted
            ]
        );
        assert_eq!(scene.receipts().len(), 2, "the stopped run wrote nothing");
        assert_eq!(read(&operator), left, "and the three records still await");

        let again = operator.reconcile_attention_ledger_records_behind_the_boundary(
            REALM,
            &namespace,
            &left,
            "operator@host",
            "adopted after the host opted in",
        );
        assert!(
            again.iter().all(|outcome| matches!(
                outcome,
                AttentionAwaitingRecordOutcome::Reconciled { .. }
            )),
            "{again:?}"
        );
        assert!(read(&operator).is_empty());
        assert_eq!(scene.receipts().len(), 5);
    }

    /// EVERY REFUSAL IS TYPED AND WRITES NOTHING. A statement that differs
    /// from what the store reads in the start count, the binding revision or
    /// the item revision is the machine's refusal; an act that names nobody
    /// or gives no reason is the store's; a binding that does not exist and a
    /// store without a ledger are answers of their own. The record and the
    /// receipts are as they were after each.
    #[tokio::test]
    async fn every_refusal_is_typed_and_writes_nothing() {
        let scene = Scene::enrolled();
        let (item, binding) = scene.goal("refused acts").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let started = record_of(&scene.view(&binding).await);
        let operator = scene.operator();
        let good = statement(&binding, &item, 1);

        let machine_refused = [
            (
                "an earlier attempt",
                AttentionOperatorReconciliation {
                    starts: 0,
                    ..good.clone()
                },
            ),
            (
                "an attempt that was never made",
                AttentionOperatorReconciliation {
                    starts: 2,
                    ..good.clone()
                },
            ),
            (
                "another binding revision",
                AttentionOperatorReconciliation {
                    binding_revision: good.binding_revision + 1,
                    ..good.clone()
                },
            ),
            (
                "an older item revision",
                AttentionOperatorReconciliation {
                    item_revision: good.item_revision - 1,
                    ..good.clone()
                },
            ),
            (
                "a newer item revision",
                AttentionOperatorReconciliation {
                    item_revision: good.item_revision + 1,
                    ..good.clone()
                },
            ),
        ];
        for (what, act) in &machine_refused {
            let refusal = reconcile(&operator, &binding, act).expect_err(what);
            assert_eq!(refusal, GUARD_REJECTED, "{what}");
            assert_eq!(record_of(&scene.view(&binding).await), started, "{what}");
        }

        let unattributed = [
            (
                "no principal",
                AttentionOperatorReconciliation {
                    principal: "  ".to_string(),
                    ..good.clone()
                },
            ),
            (
                "no reason",
                AttentionOperatorReconciliation {
                    reason: String::new(),
                    ..good.clone()
                },
            ),
        ];
        for (what, act) in &unattributed {
            let refusal = reconcile(&operator, &binding, act).expect_err(what);
            assert_eq!(refusal.kind(), "invalid_input", "{what}: {refusal:?}");
            assert_eq!(record_of(&scene.view(&binding).await), started, "{what}");
        }

        let mut elsewhere = binding.clone();
        elsewhere.binding_id = crate::WorkAttentionBindingId::generated();
        assert_eq!(
            reconcile(&operator, &elsewhere, &good),
            Err(AttentionReconciliationRefusal::BindingNotFound)
        );
        assert!(
            scene.receipts().is_empty(),
            "a refused act leaves no receipt"
        );

        let bare = Scene::bare(true);
        let (bare_item, bare_binding) = bare.goal("a store without a ledger").await;
        let bare_operator = bare.operator();
        let refusal = reconcile(
            &bare_operator,
            &bare_binding,
            &statement(&bare_binding, &bare_item, 0),
        )
        .expect_err("no ledger");
        assert_eq!(refusal, AttentionReconciliationRefusal::NoLedger);
        assert_eq!(refusal.kind(), "no_ledger");
        assert_eq!(
            bare_operator.attention_ledger_records_awaiting_reconciliation(
                REALM,
                &WorkNamespace::default(),
                AttentionReconciliationScope::RecordsBehindTheBoundary,
            ),
            Err(AttentionReconciliationRefusal::NoLedger)
        );
        assert_eq!(
            bare_operator.attention_ledger_namespace_rows(),
            Err(AttentionReconciliationRefusal::NoLedger)
        );
        assert_eq!(
            bare.view(&bare_binding).await,
            AttentionWeighingView::NoLedger
        );
    }

    /// THE OPERATOR'S HANDLE CREATES AND MIGRATES NOTHING. A path with no
    /// file is refused and stays without one; an existing file is read
    /// through the handle with its bytes unchanged.
    #[tokio::test]
    async fn the_existing_file_handle_creates_nothing_and_reads_without_writing() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let absent = dir.path().join("workgraph.sqlite3");
        assert!(matches!(
            SqliteWorkGraphStore::open_existing(&absent),
            Err(WorkGraphError::BackingStoreUnavailable { .. })
        ));
        assert!(!absent.exists(), "the refused open made no file");

        let scene = Scene::enrolled();
        let (item, binding) = scene.goal("read by an operator").await;
        let item = scene.start_a_turn(&binding, &item).await;
        let path = Scene::path(&scene.dir);
        let Scene {
            dir: _dir,
            store,
            service,
            witness,
        } = scene;
        drop(service);
        drop(store);
        let before = std::fs::read(&path).expect("the file");
        let operator = SqliteWorkGraphStore::open_existing(&path).expect("the existing file");
        operator
            .hold_attention_continuity_witness(witness)
            .expect("the handle takes the witness");
        let reading = operator
            .read_attention_weighing(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                false,
            )
            .await
            .expect("the read");
        assert_eq!(
            record_of(&reading.ledger),
            (AttentionWeighingRecordValue::Started, 1, item.revision)
        );
        assert_eq!(
            awaiting(&operator, AttentionReconciliationScope::NamedRecord),
            vec![binding.binding_id.as_str().to_string()]
        );
        assert_eq!(
            operator
                .attention_ledger_namespace_rows()
                .expect("the listing")
                .len(),
            1
        );
        drop(operator);
        assert_eq!(
            std::fs::read(&path).expect("the file"),
            before,
            "the reads left the file's bytes as they were"
        );
    }
}
