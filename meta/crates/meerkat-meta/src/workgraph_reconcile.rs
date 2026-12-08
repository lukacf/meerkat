//! `meta_gateway storage-reconcile-attention`: the operator's reconciliation
//! of WorkGraph attention weighing records, on a stopped state directory.
//!
//! The attention weighing ledger records, per attention binding, whether a
//! turn is owed and which turn starts were committed, so a restart does not
//! run the same attempt twice. Its machine leaves some records for an
//! explicit, attributed act and resolves none of them by itself: a start
//! whose outcome nobody recorded, an unresolved first record (a binding
//! older than the ledger, or one that began beside an open start), and,
//! after a declared restore, every earlier record. The goal status read
//! (`meta/workgraph/goal/status`) shows such a record under
//! `attention_weighing`. This verb is how an operator resolves it while the
//! gateway is stopped.
//!
//! The machine takes one reconciliation and gives it one result: the record
//! is left baselined at the item's revision as it is then, with its start
//! count kept, so nothing is owed for the work already there and a turn is
//! owed from the item's next write. There is no outcome to choose, so the
//! operator states none. What the operator states is what it read (the
//! binding's revision, the item's revision, the record's start count), who
//! reconciles and why.
//!
//! Two forms. `--binding` names one record, which the operator judges: any
//! record a reconciliation takes, a standing start included. `--all-awaiting`
//! names every record of a realm and namespace that awaits a reconciliation
//! behind a boundary (an opt-in over goals the store already held, a
//! declared restore). Which records those are is not decided here: the run
//! lists what the ledger's own read returns
//! ([`meerkat::SqliteWorkGraphStore::attention_ledger_records_awaiting_reconciliation`],
//! the records the machine's reconciliation arm would take under that
//! scope) and reconciles exactly that list, each record by a single act of
//! its own, fenced by the values the list carries for it. The machine
//! refuses a standing start under that scope.
//!
//! A reconciliation is a resolution, and a resolution is the witness
//! holder's: the store takes it only through a handle that holds the
//! ledger's continuity witness, and only while that witness carries the
//! ledger. So the run holds the witness of the directory the operator names
//! (`--witness-dir`, the host's `workgraph_attention_continuity_witness_dir`)
//! on its own store handle before it asks anything of the ledger, through
//! the one door every operator command uses
//! ([`crate::workgraph_wiring::hold_attention_continuity_witness`]). A ledger
//! the witness does not carry (it was put back from a copy, or it was made
//! while the host held no witness) opens by a declared restore only: the
//! operator's order is `storage-declare-restore` with the witness directory
//! first, then the reconciliations.
//!
//! Nothing here judges a record. The verb holds the directory as the other
//! offline verbs do (no process hosting a runtime, and the maintenance
//! fence), opens the existing store file without creating or migrating
//! anything, shows what the store reads, and hands each statement to the
//! store's reconciliation. Whether a record takes it is
//! `WorkAttentionLifecycleMachine`'s to say; every refusal is reported by
//! the kind its owner gave it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use meerkat::{
    AttentionAwaitingRecordOutcome, AttentionContinuityView, AttentionOperatorReconciliation,
    AttentionReconciledRecord, AttentionReconciliationRefusal, AttentionReconciliationScope,
    AttentionRecordAwaitingReconciliation, AttentionWeighingView, SqliteWorkGraphStore,
    WorkAttentionBinding, WorkAttentionBindingId, WorkAttentionStatus, WorkGraphStore,
    WorkNamespace,
};
use serde::Serialize;

use crate::storage_migrate::MetaMaintenanceFence;
use crate::storage_migrate_native::NativeMigrateRefusal;
use crate::storage_migrate_native::census::{LiveRuntimeExclusion, exclude_live_runtimes};
use crate::workgraph_wiring::{
    AttentionWitnessHoldRefusal, WORKGRAPH_STORE_FILE, hold_attention_continuity_witness,
};

/// The `format` of the report `--json` prints.
pub const ATTENTION_RECONCILE_FORMAT: &str = "meerkat-meta.storage-reconcile-attention";
/// The report's `version`.
pub const ATTENTION_RECONCILE_VERSION: u64 = 1;

/// How long the hold waits for another process's operations in flight to
/// drain, as the other offline verbs wait.
const FENCE_DRAIN_DEADLINE: Duration = Duration::from_secs(10);

/// What the act asserts, said to the operator before it is made.
const WHAT_A_RECONCILIATION_ASSERTS: &str = "a reconciliation leaves a record baselined at its \
     item's revision as it is then: nothing is owed for the work already there, and a turn is \
     owed from the item's next write";

/// The operator's order, said where a run shows records to reconcile and
/// where the ledger answers that it is not carried.
const THE_OPERATORS_ORDER: &str = "the ledger takes a reconciliation only through its continuity \
     witness (--witness-dir) and only while the witness carries it: after the state directory \
     was put back from a copy, or when the ledger was made while the host held no witness, run \
     meta_gateway storage-declare-restore with the witness directory first";

/// The verb's usage text.
pub const STORAGE_RECONCILE_ATTENTION_USAGE: &str = "usage: meta_gateway \
     storage-reconcile-attention --state-dir <dir> --realm <realm> [--namespace <namespace>] \
     --binding <binding id> [--witness-dir <dir>] [--starts <n> --binding-revision <n> \
     --item-revision <n> --principal <who> --reason <why> --apply] [--json]\n\
     \x20      meta_gateway storage-reconcile-attention --state-dir <dir> --realm <realm> \
     [--namespace <namespace>] --all-awaiting --witness-dir <dir> [--principal <who> \
     --reason <why> --apply] [--json]\n\
     Reconcile attention weighing records of a stopped state directory's \
     WorkGraph store.\n\
     The attention weighing ledger remembers, per attention binding, which \
     turn starts were committed, so a restart does not run the same attempt \
     twice. It resolves some records only by an operator's act: a start whose \
     outcome was never recorded (the record reads `started`), a binding that \
     is older than the ledger or began beside such a start (`unresolved`), \
     and after a declared restore every earlier record (evidence \
     `not_carried`). The goal status read (meta/workgraph/goal/status) shows \
     them under attention_weighing, with the realm, the namespace, the \
     binding's id and revision, and the item's revision.\n\
     A reconciliation leaves a record baselined at its item's revision as it \
     is then, with its start count kept. That is what the act asserts: \
     nothing is owed for the work already there, so no attempt is started \
     again for it, and a turn is owed from the item's next write. That is \
     the only result a reconciliation has. The store keeps the principal and \
     the reason of each in a receipt.\n\
     --binding names one record, which you judge: a standing start too. \
     Without --apply the run writes nothing to the store: it shows the \
     binding's revision and status, the item's revision, the record and the \
     ledger's continuity as the store reads them, and the --apply command \
     for that record. --apply needs what you read and who you are: --starts \
     (the record's start count), --binding-revision, --item-revision, \
     --principal and --reason.\n\
     --all-awaiting names every record of the realm and namespace that \
     awaits a reconciliation behind a boundary: after the host opted in on a \
     store that already held goals, each binding that existed before \
     (`unresolved`); after a declared restore, every record of the earlier \
     epoch whatever it reads. The list is the ledger's own: the run asks the \
     store which records its machine would take and selects nothing itself. \
     Without --apply the run writes nothing to the store and lists each \
     record with its start count, its binding's revision, its item's \
     revision and why it awaits. With --apply, --principal and --reason it \
     reconciles each by an act of its own, fenced by the values listed for \
     that record; a record whose item moved since the list was read is \
     refused, stays as it was and is reported, and the others go on. A \
     record at `started` in the ledger's current epoch is never in this \
     form: it is an attempt whose outcome you judge, so name it with \
     --binding. The run stops at the first record the continuity witness \
     refuses, says how many it reconciled and which record it stopped at, \
     and exits 1.\n\
     --witness-dir is the host's continuity witness directory (the value of \
     workgraph_attention_continuity_witness_dir under [tools] in the host \
     config). The ledger takes a reconciliation, and gives its list, only \
     through its witness; the run holds the witness while it runs, as a \
     gateway does. A ledger takes a reconciliation only while its witness \
     carries it. After the state directory was put back from a copy, or when \
     the ledger was made while the host held no witness, the order is: \
     meta_gateway storage-declare-restore --state-dir <dir> --witness-dir \
     <dir> --apply first, then the reconciliations.\n\
     The ledger's machine compares what a statement names with what the \
     store holds and refuses a statement that differs, a record that needs \
     no reconciliation, a ledger its witness does not carry, and the same \
     reconciliation a second time. A refusal writes nothing for that record \
     and is reported by its kind.\n\
     Stop every process that uses the directory first: a process hosting a \
     runtime is refused, and the directory is held as storage-migrate-native \
     holds it. The store file is <dir>/workgraph.sqlite3; the verb creates \
     and migrates nothing.\n\
     --namespace defaults to `default`. --json prints the report as JSON \
     (format meerkat-meta.storage-reconcile-attention, version 1).\n\
     Exit codes: 0 shown or reconciled, 1 refused (the run, or any record of \
     it), 2 usage error.";

/// Which records a run names, and what it is asked to do with them.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    /// One binding. With a statement the run reconciles its record; without
    /// one it is a dry run.
    Binding {
        binding: String,
        statement: Option<AttentionOperatorReconciliation>,
    },
    /// Every record of the realm and namespace that awaits a reconciliation
    /// behind a boundary, as the ledger lists them. With an attribution the
    /// run reconciles each; without one it is a dry run.
    AllAwaiting { attribution: Option<Attribution> },
}

/// Who reconciles and why, for a run whose records and their values are the
/// ledger's own list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Attribution {
    principal: String,
    reason: String,
}

/// One `storage-reconcile-attention` run.
#[derive(Debug, Clone)]
pub struct AttentionReconcileRequest {
    state_dir: PathBuf,
    realm: String,
    namespace: Option<String>,
    witness_dir: Option<PathBuf>,
    target: Target,
}

impl AttentionReconcileRequest {
    fn of(state_dir: impl Into<PathBuf>, realm: impl Into<String>, target: Target) -> Self {
        Self {
            state_dir: state_dir.into(),
            realm: realm.into(),
            namespace: None,
            witness_dir: None,
            target,
        }
    }

    /// A dry run for `binding` of `realm` in `state_dir`: the record is
    /// shown and nothing is written to the store.
    pub fn show(
        state_dir: impl Into<PathBuf>,
        realm: impl Into<String>,
        binding: impl Into<String>,
    ) -> Self {
        Self::of(
            state_dir,
            realm,
            Target::Binding {
                binding: binding.into(),
                statement: None,
            },
        )
    }

    /// Reconcile the record of `binding` with the operator's statement.
    pub fn reconcile(
        state_dir: impl Into<PathBuf>,
        realm: impl Into<String>,
        binding: impl Into<String>,
        statement: AttentionOperatorReconciliation,
    ) -> Self {
        Self::of(
            state_dir,
            realm,
            Target::Binding {
                binding: binding.into(),
                statement: Some(statement),
            },
        )
    }

    /// A dry run over every record of `realm` that awaits a reconciliation
    /// behind a boundary: each is listed and nothing is written to the
    /// store.
    pub fn show_all_awaiting(state_dir: impl Into<PathBuf>, realm: impl Into<String>) -> Self {
        Self::of(state_dir, realm, Target::AllAwaiting { attribution: None })
    }

    /// Reconcile every record of `realm` that awaits a reconciliation behind
    /// a boundary, each by an act of its own under `principal` and `reason`,
    /// fenced by the values the ledger's list carries for it.
    pub fn reconcile_all_awaiting(
        state_dir: impl Into<PathBuf>,
        realm: impl Into<String>,
        principal: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self::of(
            state_dir,
            realm,
            Target::AllAwaiting {
                attribution: Some(Attribution {
                    principal: principal.into(),
                    reason: reason.into(),
                }),
            },
        )
    }

    /// The WorkGraph namespace, when it is not `default`.
    pub fn with_namespace(mut self, namespace: impl Into<String>) -> Self {
        self.namespace = Some(namespace.into());
        self
    }

    /// The host's continuity witness directory: the run holds the witness
    /// on its store handle before it asks anything of the ledger.
    pub fn with_witness_dir(mut self, witness_dir: impl Into<PathBuf>) -> Self {
        self.witness_dir = Some(witness_dir.into());
        self
    }

    fn applies(&self) -> bool {
        match &self.target {
            Target::Binding { statement, .. } => statement.is_some(),
            Target::AllAwaiting { attribution } => attribution.is_some(),
        }
    }
}

/// Why `storage-reconcile-attention` showed or wrote nothing: for the whole
/// run, or for one record of it.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionReconcileRefusal {
    /// `--namespace` or `--binding` is not a valid WorkGraph name.
    InvalidArgument {
        argument: &'static str,
        detail: String,
    },
    /// The state directory does not exist or is not a directory.
    NotADirectory,
    /// A process hosts a runtime on the directory. Stop every process that
    /// uses it.
    RuntimeInUse { file: String },
    /// A runtime lock file of the directory could not be probed.
    RuntimeLockUnreadable { file: String, detail: String },
    /// The maintenance fence could not be taken: an operation another
    /// process had in flight did not drain.
    FenceUnavailable { detail: String },
    /// The directory holds no WorkGraph store file.
    NoWorkGraphStore { file: PathBuf },
    /// The store could not be read.
    StoreUnreadable { detail: String },
    /// The continuity witness in `--witness-dir` was not held on the run's
    /// store handle: the door's own refusal. Nothing was asked of the
    /// ledger.
    Witness {
        refusal: AttentionWitnessHoldRefusal,
    },
    /// No attention binding of that id in that realm and namespace.
    BindingNotFound,
    /// The binding's item is not in the store.
    ItemNotFound,
    /// The ledger refused: the store's or the machine's own refusal of a
    /// reconciliation, or of the list of the records that await one, by its
    /// own kind.
    Ledger {
        refusal: AttentionReconciliationRefusal,
    },
}

impl AttentionReconcileRefusal {
    /// The refusal's kind, as a stable name. A ledger refusal is named by
    /// the kind the ledger gave it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::InvalidArgument { .. } => "invalid_argument",
            Self::NotADirectory => "not_a_directory",
            Self::RuntimeInUse { .. } => "runtime_in_use",
            Self::RuntimeLockUnreadable { .. } => "runtime_lock_unreadable",
            Self::FenceUnavailable { .. } => "fence_unavailable",
            Self::NoWorkGraphStore { .. } => "no_work_graph_store",
            Self::StoreUnreadable { .. } => "store_unreadable",
            Self::Witness {
                refusal: AttentionWitnessHoldRefusal::NoPlace { .. },
            } => "witness_no_place",
            Self::Witness {
                refusal: AttentionWitnessHoldRefusal::NotHeld { .. },
            } => "witness_refused",
            Self::BindingNotFound => "binding_not_found",
            Self::ItemNotFound => "item_not_found",
            Self::Ledger { refusal } => refusal.kind(),
        }
    }

    /// The hold's refusal, by its variant. The hold returns only these.
    fn of_hold(refusal: NativeMigrateRefusal) -> Self {
        match refusal {
            NativeMigrateRefusal::NotADirectory => Self::NotADirectory,
            NativeMigrateRefusal::RuntimeInUse { file } => Self::RuntimeInUse { file },
            NativeMigrateRefusal::RuntimeLockUnreadable { file, detail } => {
                Self::RuntimeLockUnreadable { file, detail }
            }
            NativeMigrateRefusal::FenceUnavailable { detail } => Self::FenceUnavailable { detail },
            other => Self::FenceUnavailable {
                detail: format!("the directory could not be held: {other:?}"),
            },
        }
    }

    fn of_read(error: meerkat::WorkGraphError) -> Self {
        Self::StoreUnreadable {
            detail: error.to_string(),
        }
    }
}

impl std::fmt::Display for AttentionReconcileRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArgument { argument, detail } => write!(f, "{argument}: {detail}"),
            Self::NotADirectory => {
                f.write_str("the state directory does not exist or is not a directory")
            }
            Self::RuntimeInUse { file } => write!(
                f,
                "a process hosts a runtime on the state directory ({file}): stop every process \
                 that uses it"
            ),
            Self::RuntimeLockUnreadable { file, detail } => write!(
                f,
                "a runtime lock of the state directory could not be probed ({file}): {detail}"
            ),
            Self::FenceUnavailable { detail } => {
                write!(f, "the maintenance fence could not be taken: {detail}")
            }
            Self::NoWorkGraphStore { file } => write!(
                f,
                "the state directory holds no WorkGraph store ({})",
                file.display()
            ),
            Self::StoreUnreadable { detail } => {
                write!(f, "the WorkGraph store could not be read: {detail}")
            }
            Self::Witness { refusal } => write!(f, "{refusal}"),
            Self::BindingNotFound => {
                f.write_str("no attention binding of that id in that realm and namespace")
            }
            Self::ItemNotFound => f.write_str("the binding's item is not in the store"),
            Self::Ledger { refusal } => write!(f, "{refusal}"),
        }
    }
}

/// One binding's record as the store reads it: what a statement names, what
/// the ledger holds for the binding, and the ledger's continuity as this
/// run's handle reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttentionRecordStanding {
    /// The binding's revision.
    pub binding_revision: u64,
    /// The binding's status.
    pub binding_status: WorkAttentionStatus,
    /// The binding's item.
    pub item: String,
    /// The item's revision.
    pub item_revision: u64,
    /// What the ledger answered for the binding.
    pub attention_weighing: AttentionWeighingView,
    /// The ledger's head and its witness, as the run's store handle reads
    /// them, with the machine's verdict over the two.
    pub attention_continuity: AttentionContinuityView,
}

/// What a run did with one record.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct AttentionRecordReport {
    /// The binding's id.
    pub binding: String,
    /// `--binding`: the record as it stood when the run read it; absent
    /// when it could not be read.
    pub before: Option<AttentionRecordStanding>,
    /// `--all-awaiting`: the record as the ledger's list carried it, with
    /// the values its reconciliation names and why it awaits.
    pub awaiting: Option<AttentionRecordAwaitingReconciliation>,
    /// Whether this run reconciled the record.
    pub reconciled: bool,
    /// `--all-awaiting`: the record the store answered for the
    /// reconciliation.
    pub reconciled_as: Option<AttentionReconciledRecord>,
    /// `--binding`: the record after the reconciliation, read back.
    pub after: Option<AttentionRecordStanding>,
    /// `--all-awaiting`: the run stopped before this record; nothing was
    /// asked for it.
    pub not_attempted: bool,
    /// Why the record was not read or not reconciled.
    pub refusal: Option<AttentionReconcileRefusal>,
}

impl AttentionRecordReport {
    fn of(binding: &WorkAttentionBindingId) -> Self {
        Self {
            binding: binding.as_str().to_string(),
            before: None,
            awaiting: None,
            reconciled: false,
            reconciled_as: None,
            after: None,
            not_attempted: false,
            refusal: None,
        }
    }
}

/// Which records a run named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionReconcileSelection {
    /// One binding, by id.
    Binding { binding: String },
    /// Every record of the realm and namespace that awaits a reconciliation
    /// behind a boundary, as the ledger lists them.
    AllAwaiting {
        /// The ledger's rows in the realm and namespace that no
        /// reconciliation can take (their binding or item is gone, or the
        /// row names another item or target): they are in no list. Absent
        /// when the run was refused before the ledger answered, or when the
        /// ledger holds no row there.
        unreachable_rows: Option<u64>,
    },
}

/// The outcome of one `storage-reconcile-attention` run.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct AttentionReconcileReport {
    pub format: &'static str,
    pub version: u64,
    pub state_dir: PathBuf,
    pub realm: String,
    pub namespace: String,
    /// The witness directory the run was given, as given.
    pub witness_dir: Option<PathBuf>,
    pub selection: AttentionReconcileSelection,
    /// Whether the run was asked to reconcile. A dry run never writes to
    /// the store.
    pub apply: bool,
    /// One entry per record the run named: the one binding, or each record
    /// of the ledger's list.
    pub records: Vec<AttentionRecordReport>,
    /// Why the whole run showed or wrote nothing.
    pub refusal: Option<AttentionReconcileRefusal>,
}

impl AttentionReconcileReport {
    /// Whether the run, or any record of it, was refused or left
    /// unattempted.
    pub fn refused(&self) -> bool {
        self.refusal.is_some()
            || self
                .records
                .iter()
                .any(|record| record.refusal.is_some() || record.not_attempted)
    }
}

/// Run `storage-reconcile-attention` for `request`.
pub async fn reconcile_attention(request: &AttentionReconcileRequest) -> AttentionReconcileReport {
    let mut report = AttentionReconcileReport {
        format: ATTENTION_RECONCILE_FORMAT,
        version: ATTENTION_RECONCILE_VERSION,
        state_dir: request.state_dir.clone(),
        realm: request.realm.clone(),
        namespace: request
            .namespace
            .clone()
            .unwrap_or_else(|| WorkNamespace::default().as_str().to_string()),
        witness_dir: request.witness_dir.clone(),
        selection: match &request.target {
            Target::Binding { binding, .. } => AttentionReconcileSelection::Binding {
                binding: binding.clone(),
            },
            Target::AllAwaiting { .. } => AttentionReconcileSelection::AllAwaiting {
                unreachable_rows: None,
            },
        },
        apply: request.applies(),
        records: Vec::new(),
        refusal: None,
    };
    if let Err(refusal) = run(request, &mut report).await {
        report.refusal = Some(refusal);
    }
    report
}

async fn run(
    request: &AttentionReconcileRequest,
    report: &mut AttentionReconcileReport,
) -> Result<(), AttentionReconcileRefusal> {
    use AttentionReconcileRefusal as Refusal;
    // The run's target with its names read: a name that is not a WorkGraph
    // name is refused before the directory is touched.
    enum Named<'a> {
        Binding {
            binding: WorkAttentionBindingId,
            statement: Option<&'a AttentionOperatorReconciliation>,
        },
        AllAwaiting {
            attribution: Option<&'a Attribution>,
        },
    }
    let namespace =
        WorkNamespace::new(report.namespace.clone()).map_err(|error| Refusal::InvalidArgument {
            argument: "--namespace",
            detail: error.to_string(),
        })?;
    let named = match &request.target {
        Target::Binding { binding, statement } => Named::Binding {
            binding: WorkAttentionBindingId::new(binding.clone()).map_err(|error| {
                Refusal::InvalidArgument {
                    argument: "--binding",
                    detail: error.to_string(),
                }
            })?,
            statement: statement.as_ref(),
        },
        Target::AllAwaiting { attribution } => Named::AllAwaiting {
            attribution: attribution.as_ref(),
        },
    };
    let state_dir = request.state_dir.as_path();
    if !state_dir.is_dir() {
        return Err(Refusal::NotADirectory);
    }
    let held = hold_directory(state_dir).await.map_err(Refusal::of_hold)?;
    let file = state_dir.join(WORKGRAPH_STORE_FILE);
    if !file.is_file() {
        return Err(Refusal::NoWorkGraphStore { file });
    }
    // The existing file, as it is: this open creates no file and applies no
    // migration, so a dry run leaves the store's bytes as they were.
    let store = SqliteWorkGraphStore::open_existing(&file).map_err(Refusal::of_read)?;
    // The witness goes on this handle before anything is asked of the
    // ledger: the store takes a resolution, and gives the list of the
    // records that await one, through the handle that holds it. Holding
    // writes nothing but the lock beside the witness, outside the state
    // directory.
    if let Some(witness_dir) = &request.witness_dir {
        hold_attention_continuity_witness(&store, state_dir, witness_dir)
            .map_err(|refusal| Refusal::Witness { refusal })?;
    }
    let realm = request.realm.as_str();
    match named {
        Named::Binding { binding, statement } => {
            let mut record = AttentionRecordReport::of(&binding);
            match standing_of_id(&store, realm, &namespace, &binding).await {
                Ok(before) => {
                    record.before = Some(before);
                    if let Some(statement) = statement {
                        reconcile_record(
                            &store,
                            realm,
                            &namespace,
                            &binding,
                            statement,
                            &mut record,
                        )
                        .await;
                    }
                }
                Err(refusal) => record.refusal = Some(refusal),
            }
            report.records.push(record);
        }
        Named::AllAwaiting { attribution } => {
            // The ledger's own list, and nothing else: which records await
            // is the machine's to say, and the read refuses before any
            // record when the ledger gives none (no ledger, no witness on
            // the handle, a ledger its witness does not carry).
            let awaiting = store
                .attention_ledger_records_awaiting_reconciliation(
                    realm,
                    &namespace,
                    AttentionReconciliationScope::RecordsBehindTheBoundary,
                )
                .map_err(|refusal| Refusal::Ledger { refusal })?;
            let unreachable_rows = store
                .attention_ledger_namespace_rows()
                .map_err(|refusal| Refusal::Ledger { refusal })?
                .into_iter()
                .find(|listed| listed.realm_id == realm && listed.namespace == namespace)
                .map(|listed| listed.unreachable_rows);
            report.selection = AttentionReconcileSelection::AllAwaiting { unreachable_rows };
            let outcomes = attribution.map(|attribution| {
                store.reconcile_attention_ledger_records_behind_the_boundary(
                    realm,
                    &namespace,
                    &awaiting,
                    &attribution.principal,
                    &attribution.reason,
                )
            });
            report.records = awaiting_reports(awaiting, outcomes);
        }
    }
    drop(held);
    Ok(())
}

/// One report per record of the ledger's list, with what became of it when
/// the run reconciled (`outcomes`, in the list's order).
fn awaiting_reports(
    awaiting: Vec<AttentionRecordAwaitingReconciliation>,
    outcomes: Option<Vec<AttentionAwaitingRecordOutcome>>,
) -> Vec<AttentionRecordReport> {
    let mut outcomes = outcomes.map(Vec::into_iter);
    awaiting
        .into_iter()
        .map(|entry| {
            let mut record = AttentionRecordReport::of(&entry.binding_id);
            record.awaiting = Some(entry);
            match outcomes.as_mut().and_then(Iterator::next) {
                Some(AttentionAwaitingRecordOutcome::Reconciled { record: reconciled }) => {
                    record.reconciled = true;
                    record.reconciled_as = Some(reconciled);
                }
                Some(AttentionAwaitingRecordOutcome::Refused { refusal }) => {
                    record.refusal = Some(AttentionReconcileRefusal::Ledger { refusal });
                }
                Some(AttentionAwaitingRecordOutcome::NotAttempted) => record.not_attempted = true,
                None => {}
            }
            record
        })
        .collect()
}

/// Hand one statement to the store's reconciliation and read the record
/// back. The answer, either way, goes into `record`.
async fn reconcile_record(
    store: &SqliteWorkGraphStore,
    realm: &str,
    namespace: &WorkNamespace,
    binding: &WorkAttentionBindingId,
    statement: &AttentionOperatorReconciliation,
    record: &mut AttentionRecordReport,
) {
    match store.reconcile_attention_ledger_record(realm, namespace, binding, statement) {
        Ok(reconciled) => {
            record.reconciled = true;
            record.reconciled_as = Some(reconciled);
        }
        Err(refusal) => {
            record.refusal = Some(AttentionReconcileRefusal::Ledger { refusal });
            return;
        }
    }
    match standing_of_id(store, realm, namespace, binding).await {
        Ok(after) => record.after = Some(after),
        Err(refusal) => record.refusal = Some(refusal),
    }
}

/// The directory held for the run: no process hosting a runtime, and the
/// maintenance fence, exactly as `storage-migrate-native` and
/// `identity-reset` hold it (their hold is private to their module).
struct HeldDirectory {
    _runtimes: LiveRuntimeExclusion,
    _fence: MetaMaintenanceFence,
}

async fn hold_directory(state_dir: &Path) -> Result<HeldDirectory, NativeMigrateRefusal> {
    let runtimes = exclude_live_runtimes(state_dir)?;
    let state_dir_owned = state_dir.to_path_buf();
    let fence = tokio::task::spawn_blocking(move || {
        MetaMaintenanceFence::acquire(&state_dir_owned, FENCE_DRAIN_DEADLINE)
    })
    .await;
    match fence {
        Ok(Ok(fence)) => Ok(HeldDirectory {
            _runtimes: runtimes,
            _fence: fence,
        }),
        Ok(Err(error)) => Err(NativeMigrateRefusal::FenceUnavailable {
            detail: error.to_string(),
        }),
        Err(error) => Err(NativeMigrateRefusal::FenceUnavailable {
            detail: format!("fence task: {error}"),
        }),
    }
}

/// Read the binding of that id, then what [`standing_of`] reads for it.
async fn standing_of_id(
    store: &SqliteWorkGraphStore,
    realm: &str,
    namespace: &WorkNamespace,
    binding: &WorkAttentionBindingId,
) -> Result<AttentionRecordStanding, AttentionReconcileRefusal> {
    let attention = store
        .get_attention(realm, namespace, binding)
        .await
        .map_err(AttentionReconcileRefusal::of_read)?
        .ok_or(AttentionReconcileRefusal::BindingNotFound)?;
    standing_of(store, realm, namespace, &attention).await
}

/// Read a binding's item and the ledger's answer for the binding. Nothing
/// is written and nothing is judged: the ledger's answers are the store's
/// own reading, with the machine's verdicts in them.
async fn standing_of(
    store: &SqliteWorkGraphStore,
    realm: &str,
    namespace: &WorkNamespace,
    attention: &WorkAttentionBinding,
) -> Result<AttentionRecordStanding, AttentionReconcileRefusal> {
    let work_ref = &attention.work_ref;
    let item = store
        .get_item(&work_ref.realm_id, &work_ref.namespace, &work_ref.item_id)
        .await
        .map_err(AttentionReconcileRefusal::of_read)?
        .ok_or(AttentionReconcileRefusal::ItemNotFound)?;
    // The host's switch decides nothing the verb shows: the ledger's answer
    // for the record is asked with the switch on whatever is passed here.
    let reading = store
        .read_attention_weighing(realm, namespace, &attention.binding_id, false)
        .await
        .map_err(AttentionReconcileRefusal::of_read)?;
    Ok(AttentionRecordStanding {
        binding_revision: attention.machine_state.revision,
        binding_status: attention.status.clone(),
        item: item.id.as_str().to_string(),
        item_revision: item.revision,
        attention_weighing: reading.ledger,
        attention_continuity: reading.continuity,
    })
}

/// A wire name: the value's own serde spelling.
fn wire_name<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        Ok(other) => other.to_string(),
        Err(error) => format!("unprintable ({error})"),
    }
}

fn weighing_text(view: &AttentionWeighingView) -> String {
    match view {
        AttentionWeighingView::NoLedger => {
            "the store has no attention weighing ledger (no_ledger)".to_string()
        }
        AttentionWeighingView::UnknownLedgerVersion { version } => format!(
            "the store's attention weighing ledger is of version {version}, which this binary \
             does not know (unknown_ledger_version)"
        ),
        AttentionWeighingView::EarlierLedgerVersion { version } => format!(
            "the store's attention weighing ledger is of the earlier version {version}: a \
             host's start under this binary migrates it (earlier_ledger_version)"
        ),
        AttentionWeighingView::UnreadableLedger => {
            "the attention weighing ledger's head cannot be read (unreadable_ledger)".to_string()
        }
        AttentionWeighingView::NoRow => {
            "the binding has no row in the attention weighing ledger (no_row)".to_string()
        }
        AttentionWeighingView::UnreadableRow => {
            "the binding's row cannot be read (unreadable_row)".to_string()
        }
        AttentionWeighingView::Row {
            record,
            starts,
            item_revision,
            row_revision,
            evidence,
            verdict,
            reconciliations,
            ..
        } => format!(
            "{}, starts {starts}, at item revision {item_revision}, evidence {}, verdict {} (row \
             revision {row_revision}, {} reconciliation(s) recorded)",
            wire_name(record),
            wire_name(evidence),
            wire_name(verdict),
            reconciliations.len(),
        ),
        AttentionWeighingView::Unanswered => {
            "the store gave no answer for the attention weighing ledger (unanswered)".to_string()
        }
        // An answer this binary does not name is shown as what it is, never
        // as one of the named answers.
        other => format!(
            "an attention weighing answer this binary does not name: {}",
            wire_name(other)
        ),
    }
}

fn continuity_text(view: &AttentionContinuityView) -> String {
    match view {
        AttentionContinuityView::NoHead => "no ledger head was read (no_head)".to_string(),
        AttentionContinuityView::Read {
            ledger_epoch,
            enrolled,
            verdict,
            ..
        } => format!(
            "{}, ledger epoch {ledger_epoch}, witness {}",
            wire_name(verdict),
            if *enrolled {
                "enrolled"
            } else {
                "not enrolled"
            },
        ),
        AttentionContinuityView::Unanswered => {
            "the store gave no answer for the ledger's continuity (unanswered)".to_string()
        }
        // As for the weighing answer: an answer this binary does not name is
        // shown as what it is.
        other => format!(
            "a continuity answer this binary does not name: {}",
            wire_name(other)
        ),
    }
}

fn standing_text(out: &mut String, label: &str, standing: &AttentionRecordStanding) {
    use std::fmt::Write as _;
    let _ = writeln!(
        out,
        "  {label}: binding revision {}, status {}; item {} at revision {}",
        standing.binding_revision,
        standing.binding_status.status_key(),
        standing.item,
        standing.item_revision,
    );
    let _ = writeln!(
        out,
        "  {label}: record {}",
        weighing_text(&standing.attention_weighing)
    );
    let _ = writeln!(
        out,
        "  {label}: continuity {}",
        continuity_text(&standing.attention_continuity)
    );
}

/// The witness directory as a run's command names it.
fn witness_dir_text(report: &AttentionReconcileReport) -> String {
    report.witness_dir.as_ref().map_or_else(
        || "<the host's witness directory>".to_string(),
        |directory| directory.display().to_string(),
    )
}

/// The lines of `--binding`: the one record before and after, and what
/// became of it.
fn binding_text(out: &mut String, report: &AttentionReconcileReport) {
    use std::fmt::Write as _;
    let Some(record) = report.records.first() else {
        return;
    };
    if let Some(before) = &record.before {
        standing_text(out, "before", before);
    }
    if record.reconciled {
        let _ = writeln!(
            out,
            "  reconciled: the store wrote the record and a receipt"
        );
    }
    if let Some(after) = &record.after {
        standing_text(out, "after", after);
    }
    match &record.refusal {
        Some(refusal) if record.reconciled => {
            let _ = writeln!(
                out,
                "  the record was reconciled, and reading it back was REFUSED ({}): {refusal}",
                refusal.kind()
            );
        }
        Some(refusal) => {
            let _ = writeln!(out, "  REFUSED ({}): {refusal}", refusal.kind());
            let _ = writeln!(out, "  nothing was written");
        }
        None if report.apply => {}
        None => {
            let _ = writeln!(out, "  nothing was written (dry run)");
            if let Some(AttentionRecordStanding {
                binding_revision,
                item_revision,
                attention_weighing: AttentionWeighingView::Row { starts, .. },
                ..
            }) = &record.before
            {
                let _ = writeln!(out, "  {WHAT_A_RECONCILIATION_ASSERTS}");
                let _ = writeln!(out, "  {THE_OPERATORS_ORDER}");
                let _ = writeln!(
                    out,
                    "  to reconcile this record (the ledger's machine decides whether it takes \
                     it), run:\n    meta_gateway storage-reconcile-attention --state-dir {} \
                     --realm {} --namespace {} --binding {} --witness-dir {} --starts {starts} \
                     --binding-revision {binding_revision} --item-revision {item_revision} \
                     --principal <who> --reason <why> --apply",
                    report.state_dir.display(),
                    report.realm,
                    report.namespace,
                    record.binding,
                    witness_dir_text(report),
                );
            }
        }
    }
}

/// The lines of `--all-awaiting`: the ledger's list, one line per record
/// with the three values its reconciliation names and why it awaits, then
/// what became of each.
fn all_awaiting_text(
    out: &mut String,
    report: &AttentionReconcileReport,
    unreachable_rows: Option<u64>,
) {
    use std::fmt::Write as _;
    if report.refusal.is_some() {
        return;
    }
    let _ = writeln!(
        out,
        "  {} record(s) await a reconciliation, as the ledger lists them",
        report.records.len()
    );
    if let Some(unreachable_rows) = unreachable_rows.filter(|rows| *rows > 0) {
        let _ = writeln!(
            out,
            "  {unreachable_rows} row(s) of the ledger are in no list: no reconciliation can \
             take a row whose binding or item is gone"
        );
    }
    for record in &report.records {
        if let Some(entry) = &record.awaiting {
            let _ = writeln!(
                out,
                "  binding {}: starts {}, binding revision {}, item revision {} (item {}, status \
                 {})",
                record.binding,
                entry.starts,
                entry.binding_revision,
                entry.item_revision,
                entry.item_id,
                entry.binding_status.status_key(),
            );
            let _ = writeln!(
                out,
                "    awaits: record {} of epoch {}, ledger epoch {}, verdict {}",
                wire_name(&entry.record),
                entry.record_epoch,
                entry.ledger_epoch,
                wire_name(&entry.verdict),
            );
        }
        if let Some(reconciled) = &record.reconciled_as {
            let _ = writeln!(
                out,
                "    reconciled: record {}, starts {}, at item revision {}",
                wire_name(&reconciled.record),
                reconciled.starts,
                reconciled.item_revision,
            );
        }
        if let Some(refusal) = &record.refusal {
            let _ = writeln!(
                out,
                "    REFUSED ({}): {refusal}; nothing was written for this record",
                refusal.kind()
            );
        }
        if record.not_attempted {
            let _ = writeln!(out, "    not attempted: the run stopped before this record");
        }
    }
    if report.apply {
        let reconciled = report
            .records
            .iter()
            .filter(|record| record.reconciled)
            .count();
        let _ = writeln!(
            out,
            "  reconciled {reconciled} of {} record(s)",
            report.records.len()
        );
        let not_attempted = report
            .records
            .iter()
            .filter(|record| record.not_attempted)
            .count();
        // A run leaves records unattempted only after the one it stopped
        // at: the last record it asked for.
        if let Some(stopped_at) = report
            .records
            .iter()
            .rev()
            .find(|record| !record.not_attempted)
            .filter(|_| not_attempted > 0)
        {
            let _ = writeln!(
                out,
                "  the run STOPPED at binding {}: {not_attempted} record(s) after it were not \
                 attempted; run it again once the witness answers",
                stopped_at.binding
            );
        }
    } else {
        let _ = writeln!(out, "  nothing was written (dry run)");
        if !report.records.is_empty() {
            let _ = writeln!(out, "  {WHAT_A_RECONCILIATION_ASSERTS}");
            let _ = writeln!(
                out,
                "  to reconcile these records, each by an act of its own with the values listed \
                 (the ledger's machine decides for each whether it takes it), run:\n    \
                 meta_gateway storage-reconcile-attention --state-dir {} --realm {} --namespace \
                 {} --all-awaiting --witness-dir {} --principal <who> --reason <why> --apply",
                report.state_dir.display(),
                report.realm,
                report.namespace,
                witness_dir_text(report),
            );
        }
    }
}

/// The report as the verb prints it without `--json`.
pub fn attention_reconcile_text(report: &AttentionReconcileReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let mode = if report.apply { "apply" } else { "dry-run" };
    let what = match &report.selection {
        AttentionReconcileSelection::Binding { binding } => format!("binding {binding}"),
        AttentionReconcileSelection::AllAwaiting { .. } => {
            "every record that awaits one".to_string()
        }
    };
    let _ = writeln!(
        out,
        "Attention reconciliation ({mode}) of {what} in realm {}, namespace {}, of {}:",
        report.realm,
        report.namespace,
        report.state_dir.display()
    );
    match &report.selection {
        AttentionReconcileSelection::Binding { .. } => binding_text(&mut out, report),
        AttentionReconcileSelection::AllAwaiting { unreachable_rows } => {
            all_awaiting_text(&mut out, report, *unreachable_rows);
        }
    }
    if let Some(refusal) = &report.refusal {
        let _ = writeln!(out, "  REFUSED ({}): {refusal}", refusal.kind());
        if matches!(
            refusal,
            AttentionReconcileRefusal::Ledger {
                refusal: AttentionReconciliationRefusal::ContinuityNotCarried
            }
        ) {
            let _ = writeln!(out, "  {THE_OPERATORS_ORDER}");
        }
        let _ = writeln!(out, "  nothing was written");
    }
    out
}

/// The verb's arguments, parsed.
#[derive(Debug)]
struct ParsedArgs {
    request: AttentionReconcileRequest,
    json: bool,
}

/// What the argument parser answered instead of a request.
#[derive(Debug, PartialEq, Eq)]
enum ArgsAnswer {
    /// `--help`: print the usage and exit 0.
    Help,
    /// A usage error: print the message and the usage, exit 2.
    Usage(String),
}

fn usage(message: &str) -> ArgsAnswer {
    ArgsAnswer::Usage(message.to_string())
}

fn parse_number(flag: &str, value: &str) -> Result<u64, ArgsAnswer> {
    value.parse::<u64>().map_err(|_| {
        ArgsAnswer::Usage(format!(
            "{flag} requires a non-negative whole number, got {value:?}"
        ))
    })
}

fn parse_args(args: &[String]) -> Result<ParsedArgs, ArgsAnswer> {
    let mut state_dir: Option<PathBuf> = None;
    let mut realm: Option<String> = None;
    let mut namespace: Option<String> = None;
    let mut binding: Option<String> = None;
    let mut all_awaiting = false;
    let mut witness_dir: Option<PathBuf> = None;
    let mut starts: Option<u64> = None;
    let mut binding_revision: Option<u64> = None;
    let mut item_revision: Option<u64> = None;
    let mut principal: Option<String> = None;
    let mut reason: Option<String> = None;
    let mut apply = false;
    let mut json = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let flag = arg.as_str();
        match flag {
            "--apply" => apply = true,
            "--json" => json = true,
            "--all-awaiting" => all_awaiting = true,
            "--help" | "-h" => return Err(ArgsAnswer::Help),
            "--state-dir" | "--realm" | "--namespace" | "--binding" | "--witness-dir"
            | "--starts" | "--binding-revision" | "--item-revision" | "--principal"
            | "--reason" => {
                let Some(value) = iter.next() else {
                    return Err(ArgsAnswer::Usage(format!("{flag} requires a value")));
                };
                match flag {
                    "--state-dir" => state_dir = Some(PathBuf::from(value)),
                    "--realm" => realm = Some(value.clone()),
                    "--namespace" => namespace = Some(value.clone()),
                    "--binding" => binding = Some(value.clone()),
                    "--witness-dir" => witness_dir = Some(PathBuf::from(value)),
                    "--starts" => starts = Some(parse_number(flag, value)?),
                    "--binding-revision" => binding_revision = Some(parse_number(flag, value)?),
                    "--item-revision" => item_revision = Some(parse_number(flag, value)?),
                    "--principal" => principal = Some(value.clone()),
                    _ => reason = Some(value.clone()),
                }
            }
            other => return Err(ArgsAnswer::Usage(format!("unknown argument {other:?}"))),
        }
    }
    let (Some(state_dir), Some(realm)) = (state_dir, realm) else {
        return Err(usage("--state-dir and --realm are required"));
    };
    let values = (starts, binding_revision, item_revision);
    let attribution = (principal, reason);
    let request = match (binding, all_awaiting) {
        (Some(_), true) => {
            return Err(usage(
                "--binding names one record and --all-awaiting every record that awaits a \
                 reconciliation: pass one of them",
            ));
        }
        (None, false) => {
            return Err(usage("one of --binding and --all-awaiting is required"));
        }
        (Some(binding), false) => match (apply, values, attribution) {
            (
                true,
                (Some(starts), Some(binding_revision), Some(item_revision)),
                (Some(principal), Some(reason)),
            ) => AttentionReconcileRequest::reconcile(
                state_dir,
                realm,
                binding,
                AttentionOperatorReconciliation {
                    scope: AttentionReconciliationScope::NamedRecord,
                    binding_revision,
                    item_revision,
                    starts,
                    principal,
                    reason,
                },
            ),
            (true, _, _) => {
                return Err(usage(
                    "--apply with --binding requires --starts, --binding-revision, \
                     --item-revision, --principal and --reason",
                ));
            }
            (false, (None, None, None), (None, None)) => {
                AttentionReconcileRequest::show(state_dir, realm, binding)
            }
            (false, _, _) => {
                return Err(usage(
                    "--starts, --binding-revision, --item-revision, --principal and --reason \
                     are the statement of a reconciliation: pass them with --apply",
                ));
            }
        },
        (None, true) => {
            if values != (None, None, None) {
                return Err(usage(
                    "--starts, --binding-revision and --item-revision name one record's values: \
                     with --all-awaiting the ledger's list carries them for each record",
                ));
            }
            match (apply, attribution) {
                (true, (Some(principal), Some(reason))) => {
                    AttentionReconcileRequest::reconcile_all_awaiting(
                        state_dir, realm, principal, reason,
                    )
                }
                (true, _) => {
                    return Err(usage(
                        "--apply with --all-awaiting requires --principal and --reason",
                    ));
                }
                (false, (None, None)) => {
                    AttentionReconcileRequest::show_all_awaiting(state_dir, realm)
                }
                (false, _) => {
                    return Err(usage(
                        "--principal and --reason are the attribution of a reconciliation: pass \
                         them with --apply",
                    ));
                }
            }
        }
    };
    let request = match namespace {
        Some(namespace) => request.with_namespace(namespace),
        None => request,
    };
    let request = match witness_dir {
        Some(witness_dir) => request.with_witness_dir(witness_dir),
        None => request,
    };
    Ok(ParsedArgs { request, json })
}

/// Maintenance verb: `meta_gateway storage-reconcile-attention`. `args` are
/// the arguments after the verb's name. Returns the process exit code: 0
/// shown or reconciled, 1 refused (the run or any record of it), 2 usage
/// error.
pub fn run_storage_reconcile_attention(args: &[String]) -> i32 {
    let ParsedArgs { request, json } = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(ArgsAnswer::Help) => {
            println!("{STORAGE_RECONCILE_ATTENTION_USAGE}");
            return 0;
        }
        Err(ArgsAnswer::Usage(message)) => {
            eprintln!("{message}\n{STORAGE_RECONCILE_ATTENTION_USAGE}");
            return 2;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("failed to start the reconciliation runtime: {error}");
            return 1;
        }
    };
    let report = runtime.block_on(reconcile_attention(&request));
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("failed to serialize the reconciliation report: {error}");
                return 1;
            }
        }
    } else {
        print!("{}", attention_reconcile_text(&report));
    }
    i32::from(report.refused())
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod tests {
    //! Rows of `meta_gateway storage-reconcile-attention`, over a real WorkGraph
    //! store file in a temporary state directory, with the ledger's continuity
    //! witness in a directory of its own outside it.
    //!
    //! Every record the rows reconcile was made by a public path: the store is
    //! opened as an opted-in host opens it, goals are created through
    //! `WorkGraphService`, and the host's start steps hold the witness, give the
    //! store its ledger and record each binding that is older than the ledger as
    //! "unresolved" (the adoption). A goal created after that start has a
    //! record the ledger began itself, which needs no reconciliation, and a
    //! declared restore puts every earlier row in an older epoch. The host is dropped before the verb runs, as a stopped
    //! gateway is: one holder has the witness at a time. A record at "started"
    //! has no public path yet: its rows are in meerkat-workgraph, beside the
    //! store's entry this verb calls (`store::attention_reconciliation`), and the
    //! Meta row for it is marked owed below.

    #![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

    use std::path::{Path, PathBuf};

    use meerkat::{
        AttentionAwaitingRecordOutcome, AttentionContinuityVerdict, AttentionContinuityView,
        AttentionDelegatedAuthority, AttentionLedgerEvidence, AttentionOperatorReconciliation,
        AttentionProjectionPolicy, AttentionReconciledRecord, AttentionReconciliationRefusal,
        AttentionReconciliationScope, AttentionRecordAwaitingReconciliation,
        AttentionWeighingRecordValue, AttentionWeighingVerdictValue, AttentionWeighingView,
        GoalAttentionTarget, GoalCreateRequest, WorkAttentionBinding, WorkAttentionBindingId,
        WorkAttentionMode, WorkAttentionStatus, WorkCompletionPolicy, WorkGraphService, WorkItem,
        WorkItemId,
    };

    use super::{
        ATTENTION_RECONCILE_FORMAT, ATTENTION_RECONCILE_VERSION, ArgsAnswer,
        AttentionReconcileRefusal, AttentionReconcileReport, AttentionReconcileRequest,
        AttentionReconcileSelection, AttentionRecordReport, Attribution, Target,
        attention_reconcile_text, awaiting_reports, hold_directory, parse_args,
        reconcile_attention,
    };
    use crate::workgraph_restore::{
        DeclareRestoreOutcome, DeclaredWitness, declare_workgraph_restore,
    };
    use crate::workgraph_wiring::{
        WORKGRAPH_STORE_FILE, open_workgraph_service_for_host, run_workgraph_start_steps,
    };

    const MOB: &str = "ops";
    const PRINCIPAL: &str = "operator@host";
    const REASON: &str = "adopted after the host opted in";

    /// The row's values of a view that is a row: the record, its start count,
    /// the item revision it stands at, the evidence and the verdict.
    type Row = (
        AttentionWeighingRecordValue,
        u64,
        u64,
        AttentionLedgerEvidence,
        AttentionWeighingVerdictValue,
    );

    /// A state directory and, outside it, the directory of the ledger's
    /// continuity witness.
    struct Scene {
        state: tempfile::TempDir,
        witness: tempfile::TempDir,
    }

    impl Scene {
        fn new() -> Self {
            Self {
                state: tempfile::tempdir().expect("state directory"),
                witness: tempfile::tempdir().expect("witness directory"),
            }
        }

        fn state_dir(&self) -> &Path {
            self.state.path()
        }

        fn witness_dir(&self) -> &Path {
            self.witness.path()
        }

        fn store_file(&self) -> PathBuf {
            self.state.path().join(WORKGRAPH_STORE_FILE)
        }

        fn store_bytes(&self) -> Vec<u8> {
            std::fs::read(self.store_file()).expect("the store file")
        }

        /// The store of the state directory, opened as a host opens it for its
        /// configuration: opted in to the ledger, with the witness directory
        /// when `with_witness`. Dropping the service is the host stopping.
        fn host(&self) -> WorkGraphService {
            let text = format!(
                "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = \"{}\"\n",
                self.witness_dir().display()
            );
            let attention =
                meerkat::WorkGraphAttentionHostKeys::from_toml_str(&text).expect("host config");
            open_workgraph_service_for_host(self.state_dir(), MOB, &attention)
                .expect("open the store")
        }

        /// The witness is lost: every witness file of the witness directory is
        /// removed (its lock stays), as when the directory was lost and made
        /// anew. The store's ledger is then one a witness is enrolled for and
        /// no witness carries.
        fn lose_the_witness(&self) {
            let mut removed = 0;
            for entry in std::fs::read_dir(self.witness_dir()).expect("the witness directory") {
                let path = entry.expect("an entry of the witness directory").path();
                if path
                    .extension()
                    .is_some_and(|extension| extension == "witness")
                {
                    std::fs::remove_file(&path).expect("remove the witness file");
                    removed += 1;
                }
            }
            assert!(removed > 0, "the host's start left a witness file");
        }

        /// A host that did not opt in.
        fn host_opted_out(&self) -> WorkGraphService {
            open_workgraph_service_for_host(
                self.state_dir(),
                MOB,
                &meerkat::WorkGraphAttentionHostKeys::default(),
            )
            .expect("open the store")
        }

        /// One life of an opted-in host that holds the witness: it opens the
        /// store, creates a goal for each title, runs its start steps (which
        /// hold the witness, give the store its ledger and record each older
        /// binding unresolved) and stops.
        async fn host_with_older_goals(
            &self,
            titles: &[&str],
        ) -> Vec<(WorkItem, WorkAttentionBinding)> {
            let host = self.host();
            let mut goals = Vec::new();
            for title in titles {
                goals.push(goal(&host, title).await);
            }
            start(&host).await;
            goals
        }

        fn show(&self, binding: &WorkAttentionBinding) -> AttentionReconcileRequest {
            AttentionReconcileRequest::show(
                self.state_dir(),
                &binding.work_ref.realm_id,
                binding.binding_id.as_str(),
            )
        }

        fn reconcile(
            &self,
            binding: &WorkAttentionBinding,
            statement: AttentionOperatorReconciliation,
        ) -> AttentionReconcileRequest {
            AttentionReconcileRequest::reconcile(
                self.state_dir(),
                &binding.work_ref.realm_id,
                binding.binding_id.as_str(),
                statement,
            )
        }

        /// The dry run through a handle that holds the witness.
        async fn shown(&self, binding: &WorkAttentionBinding) -> AttentionReconcileReport {
            reconcile_attention(&self.show(binding).with_witness_dir(self.witness_dir())).await
        }

        /// The reconciliation through a handle that holds the witness.
        async fn reconciled(
            &self,
            binding: &WorkAttentionBinding,
            statement: AttentionOperatorReconciliation,
        ) -> AttentionReconcileReport {
            reconcile_attention(
                &self
                    .reconcile(binding, statement)
                    .with_witness_dir(self.witness_dir()),
            )
            .await
        }
    }

    /// The host's start steps, as a runtime's start runs them: a runtime whose
    /// steps fail does not start, so the rows' hosts hold that they did not.
    async fn start(host: &WorkGraphService) {
        run_workgraph_start_steps(host, Default::default())
            .await
            .expect("the host's start steps");
    }

    async fn goal(host: &WorkGraphService, title: &str) -> (WorkItem, WorkAttentionBinding) {
        let goal = host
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
        (goal.item, goal.attention)
    }

    /// The statement an operator makes after reading `binding`, `item` and the
    /// record's start count.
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
            principal: PRINCIPAL.to_string(),
            reason: REASON.to_string(),
        }
    }

    fn row_of(view: &AttentionWeighingView) -> Row {
        match view {
            AttentionWeighingView::Row {
                record,
                starts,
                item_revision,
                evidence,
                verdict,
                ..
            } => (*record, *starts, *item_revision, *evidence, *verdict),
            other => panic!("the binding has no readable row: {other:?}"),
        }
    }

    /// The one record of a report whose run was not refused as a whole.
    fn only(report: &AttentionReconcileReport) -> &AttentionRecordReport {
        assert!(
            report.refusal.is_none(),
            "the run was refused: {:?}",
            report.refusal
        );
        assert_eq!(report.records.len(), 1, "{:?}", report.records);
        &report.records[0]
    }

    fn before_row(record: &AttentionRecordReport) -> Row {
        row_of(
            &record
                .before
                .as_ref()
                .expect("the record before")
                .attention_weighing,
        )
    }

    fn after_row(record: &AttentionRecordReport) -> Row {
        row_of(
            &record
                .after
                .as_ref()
                .expect("the record after")
                .attention_weighing,
        )
    }

    /// The machine's continuity verdict as the run's handle read it before.
    fn continuity_before(record: &AttentionRecordReport) -> AttentionContinuityVerdict {
        match &record
            .before
            .as_ref()
            .expect("the record before")
            .attention_continuity
        {
            AttentionContinuityView::Read { verdict, .. } => *verdict,
            other => panic!("the ledger's continuity was not read: {other:?}"),
        }
    }

    fn kind(refusal: Option<&AttentionReconcileRefusal>) -> Option<&'static str> {
        refusal.map(AttentionReconcileRefusal::kind)
    }

    fn unresolved_row() -> Row {
        (
            AttentionWeighingRecordValue::Unresolved,
            0,
            0,
            AttentionLedgerEvidence::Carried,
            AttentionWeighingVerdictValue::Unresolved,
        )
    }

    fn reconciled_row(item: &WorkItem) -> Row {
        (
            AttentionWeighingRecordValue::Baselined,
            0,
            item.revision,
            AttentionLedgerEvidence::Carried,
            AttentionWeighingVerdictValue::UpToDate,
        )
    }

    /// A DRY RUN SHOWS THE RECORD AND CHANGES NO BYTE OF THE STORE. For a
    /// binding the host's start recorded unresolved, the default run reports
    /// the binding's revision, the item's revision, the record and the ledger's
    /// continuity as the store reads them through the witness, refuses nothing,
    /// and leaves the store file's bytes exactly as they were. Its text says
    /// what the act asserts and the operator's order, and names the `--apply`
    /// command with the values it read. A dry run that names no witness
    /// directory still shows the record and writes nothing.
    #[tokio::test]
    async fn a_dry_run_shows_the_record_and_changes_no_byte() {
        let scene = Scene::new();
        let goals = scene
            .host_with_older_goals(&["older than the ledger"])
            .await;
        let (item, binding) = &goals[0];
        let bytes = scene.store_bytes();

        let report = scene.shown(binding).await;
        assert!(!report.refused(), "{report:?}");
        assert!(!report.apply);
        assert_eq!(
            report.selection,
            AttentionReconcileSelection::Binding {
                binding: binding.binding_id.as_str().to_string()
            }
        );
        let record = only(&report);
        assert!(!record.reconciled);
        assert!(record.after.is_none());
        let standing = record.before.as_ref().expect("the record before");
        assert_eq!(standing.binding_revision, binding.machine_state.revision);
        assert_eq!(standing.item, item.id.as_str());
        assert_eq!(standing.item_revision, item.revision);
        assert_eq!(before_row(record), unresolved_row());
        assert_eq!(
            continuity_before(record),
            AttentionContinuityVerdict::Carried
        );
        assert_eq!(
            scene.store_bytes(),
            bytes,
            "a dry run leaves the store file's bytes as they were"
        );

        let text = attention_reconcile_text(&report);
        assert!(text.contains("(dry-run)"), "{text}");
        assert!(text.contains("record unresolved, starts 0"), "{text}");
        assert!(text.contains("continuity carried"), "{text}");
        assert!(text.contains("nothing was written (dry run)"), "{text}");
        assert!(
            text.contains("nothing is owed for the work already there"),
            "{text}"
        );
        assert!(
            text.contains(
                "run meta_gateway storage-declare-restore with the witness directory first"
            ),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "--binding {} --witness-dir {} --starts 0 --binding-revision {} --item-revision {} \
             --principal <who> --reason <why> --apply",
                binding.binding_id,
                scene.witness_dir().display(),
                binding.machine_state.revision,
                item.revision
            )),
            "{text}"
        );

        let unwitnessed = reconcile_attention(&scene.show(binding)).await;
        assert!(!unwitnessed.refused(), "{unwitnessed:?}");
        let (record_value, starts, ..) = before_row(only(&unwitnessed));
        assert_eq!(
            (record_value, starts),
            (AttentionWeighingRecordValue::Unresolved, 0)
        );
        assert!(
            attention_reconcile_text(&unwitnessed)
                .contains("--witness-dir <the host's witness directory>"),
            "{}",
            attention_reconcile_text(&unwitnessed)
        );
        assert_eq!(scene.store_bytes(), bytes);
    }

    /// APPLY RECONCILES THE RECORD, ONCE. With the operator's statement, through
    /// the witness, the record is left baselined at the item's revision with
    /// its count kept, the store keeps a receipt, and the run reports the record
    /// after: nothing is owed at that revision. The same statement a second
    /// time is the machine's refusal and writes nothing.
    #[tokio::test]
    async fn apply_reconciles_an_unresolved_record_and_a_second_apply_is_refused() {
        let scene = Scene::new();
        let goals = scene.host_with_older_goals(&["closed by the opt-in"]).await;
        let (item, binding) = &goals[0];
        let act = statement(binding, item, 0);

        let report = scene.reconciled(binding, act.clone()).await;
        assert!(!report.refused(), "{report:?}");
        assert!(report.apply);
        let record = only(&report);
        assert!(record.reconciled);
        assert_eq!(before_row(record), unresolved_row());
        assert_eq!(after_row(record), reconciled_row(item));
        let text = attention_reconcile_text(&report);
        assert!(text.contains("(apply)"), "{text}");
        assert!(
            text.contains("before: record unresolved, starts 0"),
            "{text}"
        );
        assert!(text.contains("after: record baselined, starts 0"), "{text}");
        assert!(text.contains("1 reconciliation(s) recorded"), "{text}");

        let settled = scene.store_bytes();
        let again = scene.reconciled(binding, act).await;
        assert!(again.refused());
        let refused = only(&again);
        assert_eq!(kind(refused.refusal.as_ref()), Some("machine_refused"));
        assert!(matches!(
            refused.refusal,
            Some(AttentionReconcileRefusal::Ledger { .. })
        ));
        assert!(!refused.reconciled);
        assert!(refused.after.is_none());
        assert_eq!(
            before_row(refused),
            reconciled_row(item),
            "the refused run read the reconciled record"
        );
        assert_eq!(
            scene.store_bytes(),
            settled,
            "a refused reconciliation writes nothing"
        );
        let text = attention_reconcile_text(&again);
        assert!(text.contains("REFUSED (machine_refused)"), "{text}");
        assert!(text.contains("nothing was written"), "{text}");
    }

    /// A RECONCILIATION IS THE WITNESS HOLDER'S. On a ledger the host's witness
    /// is enrolled for, a run that names no witness directory reconciles
    /// nothing: the store answers `witness_not_held` and the store's bytes
    /// stand. The same statement with the witness directory is taken.
    #[tokio::test]
    async fn apply_without_the_witness_is_refused_typed_and_writes_nothing() {
        let scene = Scene::new();
        let goals = scene
            .host_with_older_goals(&["the witness was not named"])
            .await;
        let (item, binding) = &goals[0];
        let bytes = scene.store_bytes();

        let report =
            reconcile_attention(&scene.reconcile(binding, statement(binding, item, 0))).await;
        let record = only(&report);
        assert_eq!(kind(record.refusal.as_ref()), Some("witness_not_held"));
        assert!(!record.reconciled);
        assert_eq!(scene.store_bytes(), bytes);
        let text = attention_reconcile_text(&report);
        assert!(text.contains("REFUSED (witness_not_held)"), "{text}");

        let report = scene.reconciled(binding, statement(binding, item, 0)).await;
        assert!(!report.refused(), "{report:?}");
        assert!(only(&report).reconciled);
    }

    /// A RECORD THAT NEEDS NO RECONCILIATION, AND A STATEMENT THAT DIFFERS FROM
    /// THE STORE, ARE THE MACHINE'S REFUSAL. A record the ledger itself began
    /// and its evidence carries (a goal created after the ledger), neither
    /// started nor unresolved, is not one a reconciliation takes. For an unresolved record, a statement that names
    /// another start count, another binding revision or another item revision
    /// is refused, and one that names nobody is refused by the store. Each
    /// refusal is typed and leaves the store file's bytes as they were; the
    /// statement that names what the store holds is then accepted.
    #[tokio::test]
    async fn a_record_or_a_statement_the_machine_does_not_take_is_refused_typed() {
        let scene = Scene::new();
        let goals = scene
            .host_with_older_goals(&["older than the ledger"])
            .await;
        let (item, binding) = &goals[0];
        let (settled_item, settled) = {
            let host = scene.host();
            start(&host).await;
            goal(&host, "created after the ledger").await
        };
        let bytes = scene.store_bytes();

        let report = scene
            .reconciled(&settled, statement(&settled, &settled_item, 0))
            .await;
        let record = only(&report);
        assert_eq!(kind(record.refusal.as_ref()), Some("machine_refused"));
        let settled_row = before_row(record);
        assert!(
            !matches!(
                settled_row.0,
                AttentionWeighingRecordValue::Unresolved | AttentionWeighingRecordValue::Started
            ),
            "{settled_row:?}"
        );
        assert_eq!(settled_row.3, AttentionLedgerEvidence::Carried);

        let good = statement(binding, item, 0);
        let differing = [
            (
                "an attempt that was never made",
                AttentionOperatorReconciliation {
                    starts: 1,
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
        for (what, act) in differing {
            let report = scene.reconciled(binding, act).await;
            let record = only(&report);
            assert_eq!(
                kind(record.refusal.as_ref()),
                Some("machine_refused"),
                "{what}"
            );
            assert!(!record.reconciled, "{what}");
            assert_eq!(before_row(record), unresolved_row(), "{what}");
        }

        let unattributed = scene
            .reconciled(
                binding,
                AttentionOperatorReconciliation {
                    principal: " ".to_string(),
                    ..good.clone()
                },
            )
            .await;
        assert_eq!(
            kind(only(&unattributed).refusal.as_ref()),
            Some("invalid_input")
        );

        assert_eq!(
            scene.store_bytes(),
            bytes,
            "no refused reconciliation wrote to the store file"
        );
        let report = scene.reconciled(binding, good).await;
        assert!(!report.refused(), "{report:?}");
        assert!(only(&report).reconciled);
    }

    /// THE OPERATOR'S ORDER: THE DECLARED RESTORE FIRST, THEN THE
    /// RECONCILIATION. A host that opted in started with its witness directory
    /// and stopped, and the witness file was then lost: the store's ledger is
    /// one no witness carries. A reconciliation through the witness directory
    /// is then the machine's refusal and writes nothing. After
    /// `storage-declare-restore` with the witness directory the witness carries
    /// the ledger, the record is of an older epoch, and the same statement is
    /// taken.
    #[tokio::test]
    async fn a_ledger_that_is_not_carried_takes_a_reconciliation_only_after_the_declared_restore() {
        let scene = Scene::new();
        let (item, binding) = scene
            .host_with_older_goals(&["the witness was lost"])
            .await
            .remove(0);
        scene.lose_the_witness();
        let bytes = scene.store_bytes();

        let shown = scene.shown(&binding).await;
        assert_eq!(
            continuity_before(only(&shown)),
            AttentionContinuityVerdict::NotCarried
        );
        assert!(
            attention_reconcile_text(&shown).contains("continuity not_carried"),
            "{}",
            attention_reconcile_text(&shown)
        );
        let act = statement(&binding, &item, 0);
        let refused = scene.reconciled(&binding, act.clone()).await;
        let record = only(&refused);
        assert_eq!(kind(record.refusal.as_ref()), Some("machine_refused"));
        assert!(!record.reconciled);
        assert!(
            attention_reconcile_text(&refused).contains("declare the restore"),
            "{}",
            attention_reconcile_text(&refused)
        );
        assert_eq!(scene.store_bytes(), bytes);

        let declared =
            declare_workgraph_restore(scene.state_dir(), Some(scene.witness_dir()), true);
        assert!(
            matches!(
                declared.outcome,
                DeclareRestoreOutcome::Declared {
                    witness: DeclaredWitness::Seated,
                    ..
                }
            ),
            "{declared:?}"
        );

        let shown = scene.shown(&binding).await;
        let record = only(&shown);
        assert_eq!(
            continuity_before(record),
            AttentionContinuityVerdict::Carried
        );
        let (record_value, _, _, evidence, verdict) = before_row(record);
        assert_eq!(
            (record_value, evidence, verdict),
            (
                AttentionWeighingRecordValue::Unresolved,
                AttentionLedgerEvidence::NotCarried,
                AttentionWeighingVerdictValue::Untrusted
            )
        );
        let report = scene.reconciled(&binding, act).await;
        assert!(!report.refused(), "{report:?}");
        assert_eq!(after_row(only(&report)), reconciled_row(&item));
    }

    /// ONE HOLDER HAS THE WITNESS AT A TIME. While a host that holds the witness
    /// is alive, a run that names the witness directory is refused by the door
    /// that takes hold of it, before anything is asked of the ledger, and the
    /// store's bytes stand. Once the host has stopped the same run is taken.
    #[tokio::test]
    async fn a_witness_another_holder_has_open_is_refused_by_the_door() {
        let scene = Scene::new();
        let host = scene.host();
        let (item, binding) = goal(&host, "the host is still alive").await;
        start(&host).await;
        let bytes = scene.store_bytes();

        let report = scene
            .reconciled(&binding, statement(&binding, &item, 0))
            .await;
        assert_eq!(kind(report.refusal.as_ref()), Some("witness_refused"));
        assert!(
            matches!(
                report.refusal,
                Some(AttentionReconcileRefusal::Witness { .. })
            ),
            "{:?}",
            report.refusal
        );
        assert!(report.records.is_empty(), "the ledger was not asked");
        assert_eq!(scene.store_bytes(), bytes);
        let text = attention_reconcile_text(&report);
        assert!(text.contains("REFUSED (witness_refused)"), "{text}");

        drop(host);
        let report = scene
            .reconciled(&binding, statement(&binding, &item, 0))
            .await;
        assert!(!report.refused(), "{report:?}");
        assert!(only(&report).reconciled);
    }

    /// A DIRECTORY A RUNTIME USES IS REFUSED. While a process holds the
    /// directory's Meta runtime lock, the dry run and the reconciliation are
    /// both refused before the store is read, and the store's bytes stand. Once
    /// the lock is released the same statement is accepted.
    #[tokio::test]
    async fn a_directory_a_runtime_uses_is_refused() {
        let scene = Scene::new();
        let goals = scene
            .host_with_older_goals(&["the gateway is still running"])
            .await;
        let (item, binding) = &goals[0];
        let bytes = scene.store_bytes();
        let lock = std::fs::File::create(scene.state_dir().join("meta-runtime.lock"))
            .expect("the runtime lock file");
        lock.try_lock_shared().expect("a runtime's lock");

        for report in [
            scene.shown(binding).await,
            scene.reconciled(binding, statement(binding, item, 0)).await,
        ] {
            assert_eq!(kind(report.refusal.as_ref()), Some("runtime_in_use"));
            assert!(
                matches!(
                    &report.refusal,
                    Some(AttentionReconcileRefusal::RuntimeInUse { file })
                        if file.ends_with("meta-runtime.lock")
                ),
                "{:?}",
                report.refusal
            );
            assert!(report.records.is_empty(), "the store was not read");
            let text = attention_reconcile_text(&report);
            assert!(text.contains("REFUSED (runtime_in_use)"), "{text}");
        }
        assert_eq!(scene.store_bytes(), bytes);

        lock.unlock().expect("the runtime stops");
        let report = scene.reconciled(binding, statement(binding, item, 0)).await;
        assert!(!report.refused(), "{report:?}");
        assert!(only(&report).reconciled);
    }

    /// THE RUN HOLDS THE MAINTENANCE FENCE OVER THE STORE FILE. The hold the
    /// verb takes fences the directory's WorkGraph store with its other
    /// databases.
    #[tokio::test]
    async fn the_hold_fences_the_work_graph_store() {
        let scene = Scene::new();
        scene.host_with_older_goals(&["fenced"]).await;
        let held = hold_directory(scene.state_dir())
            .await
            .expect("the directory's hold");
        assert!(
            held._fence
                .fenced_databases()
                .iter()
                .any(|database| database.ends_with(WORKGRAPH_STORE_FILE)),
            "{:?}",
            held._fence.fenced_databases()
        );
    }

    /// EVERY "NOTHING TO RECONCILE" IS AN ANSWER OF ITS OWN. A path that is not
    /// a directory, a directory without a store file (none is created), a
    /// binding id that is not a WorkGraph name, a binding the store does not
    /// hold, and a store without a ledger (a host that did not opt in) each
    /// answer by their own kind. The dry run of a store without a ledger shows
    /// that and refuses nothing.
    #[tokio::test]
    async fn nothing_to_reconcile_answers_by_kind() {
        let nowhere = tempfile::tempdir().expect("a directory");
        let missing = nowhere.path().join("no-such-state-dir");
        let report = reconcile_attention(&AttentionReconcileRequest::show(
            &missing,
            "mob.ops",
            "attention_x",
        ))
        .await;
        assert_eq!(kind(report.refusal.as_ref()), Some("not_a_directory"));

        let report = reconcile_attention(&AttentionReconcileRequest::show(
            nowhere.path(),
            "mob.ops",
            "attention_x",
        ))
        .await;
        assert_eq!(kind(report.refusal.as_ref()), Some("no_work_graph_store"));
        assert!(
            !nowhere.path().join(WORKGRAPH_STORE_FILE).exists(),
            "the verb created no store file"
        );

        let scene = Scene::new();
        let (item, binding) = {
            let host = scene.host_opted_out();
            let made = goal(&host, "a host that did not opt in").await;
            start(&host).await;
            made
        };
        let realm = binding.work_ref.realm_id.clone();
        let report = reconcile_attention(&AttentionReconcileRequest::show(
            scene.state_dir(),
            &realm,
            "  ",
        ))
        .await;
        assert_eq!(kind(report.refusal.as_ref()), Some("invalid_argument"));
        assert!(report.records.is_empty());

        let report = reconcile_attention(&AttentionReconcileRequest::show(
            scene.state_dir(),
            &realm,
            "attention_unknown",
        ))
        .await;
        assert_eq!(
            kind(only(&report).refusal.as_ref()),
            Some("binding_not_found")
        );
        assert!(report.refused());

        let report = reconcile_attention(&scene.show(&binding).with_namespace("another")).await;
        assert_eq!(
            kind(only(&report).refusal.as_ref()),
            Some("binding_not_found")
        );

        let shown = reconcile_attention(&scene.show(&binding)).await;
        assert!(!shown.refused(), "{shown:?}");
        assert_eq!(
            only(&shown)
                .before
                .as_ref()
                .map(|standing| &standing.attention_weighing),
            Some(&AttentionWeighingView::NoLedger)
        );
        let text = attention_reconcile_text(&shown);
        assert!(text.contains("(no_ledger)"), "{text}");
        assert!(
            !text.contains("--apply"),
            "no command is named for a binding without a row: {text}"
        );

        let report = scene
            .reconciled(&binding, statement(&binding, &item, 0))
            .await;
        let record = only(&report);
        assert_eq!(kind(record.refusal.as_ref()), Some("no_ledger"));
        assert!(!record.reconciled);
    }

    /// THE JSON REPORT NAMES ITS FORMAT AND EVERY KIND. The report an
    /// operator's tooling reads carries its format and version, what the run
    /// named, the record under the ledger's own tag with the ledger's
    /// continuity beside it, and a refusal under its kind with the ledger's
    /// refusal nested as the ledger gave it.
    #[tokio::test]
    async fn the_json_report_names_its_format_and_kinds() {
        let scene = Scene::new();
        let goals = scene.host_with_older_goals(&["read by tooling"]).await;
        let (item, binding) = &goals[0];

        let shown = serde_json::to_value(scene.shown(binding).await).expect("json");
        assert_eq!(shown["format"], "meerkat-meta.storage-reconcile-attention");
        assert_eq!(shown["version"], 1);
        assert_eq!(shown["apply"], false);
        assert_eq!(
            shown["witness_dir"],
            scene.witness_dir().to_str().expect("a UTF-8 path")
        );
        assert_eq!(shown["selection"]["kind"], "binding");
        assert_eq!(shown["selection"]["binding"], binding.binding_id.as_str());
        let record = &shown["records"][0];
        assert_eq!(record["binding"], binding.binding_id.as_str());
        assert_eq!(record["reconciled"], false);
        assert_eq!(record["before"]["attention_weighing"]["ledger"], "row");
        assert_eq!(
            record["before"]["attention_weighing"]["record"],
            "unresolved"
        );
        assert_eq!(record["before"]["attention_weighing"]["starts"], 0);
        assert_eq!(
            record["before"]["attention_continuity"]["continuity"],
            "read"
        );
        assert_eq!(
            record["before"]["attention_continuity"]["verdict"],
            "carried"
        );
        assert_eq!(record["before"]["binding_status"]["state"], "active");
        assert!(record["refusal"].is_null());
        assert!(shown["refusal"].is_null());

        let refused =
            serde_json::to_value(scene.reconciled(binding, statement(binding, item, 7)).await)
                .expect("json");
        let refusal = &refused["records"][0]["refusal"];
        assert_eq!(refusal["kind"], "ledger");
        assert_eq!(refusal["refusal"]["kind"], "machine_refused");
        assert_eq!(refusal["refusal"]["refusal"], "guard_rejected");

        let unwitnessed = serde_json::to_value(
            reconcile_attention(&scene.reconcile(binding, statement(binding, item, 0))).await,
        )
        .expect("json");
        assert_eq!(
            unwitnessed["records"][0]["refusal"]["refusal"]["kind"],
            "witness_not_held"
        );
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(ToString::to_string).collect()
    }

    fn usage_error(values: &[&str]) -> String {
        match parse_args(&args(values)) {
            Err(ArgsAnswer::Usage(message)) => message,
            other => panic!("expected a usage error, got {other:?}"),
        }
    }

    /// THE ARGUMENTS. The dry run needs the directory, the realm and the
    /// binding; `--apply` needs the whole statement; the witness directory goes
    /// with either. A statement without `--apply`, an unknown argument, a
    /// missing value and a value that is not a number are usage errors, and
    /// `--help` is the usage.
    #[test]
    fn the_arguments_are_a_dry_run_or_a_whole_statement() {
        let base = [
            "--state-dir",
            "/state",
            "--realm",
            "mob.ops",
            "--binding",
            "attention_1",
        ];

        let parsed = parse_args(&args(&base)).expect("a dry run");
        assert!(!parsed.json);
        assert_eq!(parsed.request.state_dir, PathBuf::from("/state"));
        assert_eq!(parsed.request.realm, "mob.ops");
        assert_eq!(parsed.request.namespace, None);
        assert_eq!(parsed.request.witness_dir, None);
        assert_eq!(
            parsed.request.target,
            Target::Binding {
                binding: "attention_1".to_string(),
                statement: None
            }
        );

        let mut whole = base.to_vec();
        whole.extend([
            "--namespace",
            "ops",
            "--witness-dir",
            "/witness",
            "--starts",
            "1",
            "--binding-revision",
            "3",
            "--item-revision",
            "7",
            "--principal",
            PRINCIPAL,
            "--reason",
            REASON,
            "--apply",
            "--json",
        ]);
        let parsed = parse_args(&args(&whole)).expect("an apply");
        assert!(parsed.json);
        assert_eq!(parsed.request.namespace.as_deref(), Some("ops"));
        assert_eq!(parsed.request.witness_dir, Some(PathBuf::from("/witness")));
        assert_eq!(
            parsed.request.target,
            Target::Binding {
                binding: "attention_1".to_string(),
                statement: Some(AttentionOperatorReconciliation {
                    scope: AttentionReconciliationScope::NamedRecord,
                    binding_revision: 3,
                    item_revision: 7,
                    starts: 1,
                    principal: PRINCIPAL.to_string(),
                    reason: REASON.to_string(),
                })
            }
        );

        let mut witnessed = base.to_vec();
        witnessed.extend(["--witness-dir", "/witness"]);
        let parsed = parse_args(&args(&witnessed)).expect("a dry run through the witness");
        assert_eq!(parsed.request.witness_dir, Some(PathBuf::from("/witness")));
        assert!(matches!(
            parsed.request.target,
            Target::Binding {
                statement: None,
                ..
            }
        ));

        assert!(
            usage_error(&["--realm", "mob.ops", "--binding", "attention_1"]).contains("required")
        );
        assert!(
            usage_error(&["--state-dir", "/state", "--realm", "mob.ops"])
                .contains("one of --binding and --all-awaiting is required")
        );
        let mut partial = base.to_vec();
        partial.extend(["--starts", "1", "--apply"]);
        assert!(usage_error(&partial).contains("--apply with --binding requires"));
        let mut stray = base.to_vec();
        stray.extend(["--starts", "1"]);
        assert!(usage_error(&stray).contains("pass them with --apply"));
        let mut unknown = base.to_vec();
        unknown.push("--outcome");
        assert!(usage_error(&unknown).contains("unknown argument"));
        let mut valueless = base.to_vec();
        valueless.push("--reason");
        assert!(usage_error(&valueless).contains("--reason requires a value"));
        let mut wordy = base.to_vec();
        wordy.extend(["--starts", "one"]);
        assert!(usage_error(&wordy).contains("--starts requires a non-negative whole number"));
        assert!(matches!(
            parse_args(&args(&["--help"])),
            Err(ArgsAnswer::Help)
        ));
    }

    /// THE STARTED ROW, OWED. A record at "started" has no public path in this
    /// tree: no host hands a real turn through the ledger yet. Its rows through
    /// the store's entry are in meerkat-workgraph
    /// (`store::attention_reconciliation::tests`). This Meta row is written when
    /// the turn producer's wiring gives a host a public start: a started record
    /// is shown by the dry run, reconciled with `--starts 1` and refused a
    /// second time.
    #[test]
    #[ignore = "owed: a started record has no public path until the turn producer is wired"]
    fn apply_reconciles_a_started_record_made_by_a_host() {
        panic!("not written: no host starts an attention turn in this tree");
    }

    /// The dry run of `--all-awaiting` through a handle that holds the witness.
    async fn listed(scene: &Scene, realm: &str) -> AttentionReconcileReport {
        reconcile_attention(
            &AttentionReconcileRequest::show_all_awaiting(scene.state_dir(), realm)
                .with_witness_dir(scene.witness_dir()),
        )
        .await
    }

    /// `--all-awaiting --apply` through a handle that holds the witness.
    async fn reconciled_all(scene: &Scene, realm: &str) -> AttentionReconcileReport {
        reconcile_attention(
            &AttentionReconcileRequest::reconcile_all_awaiting(
                scene.state_dir(),
                realm,
                PRINCIPAL,
                REASON,
            )
            .with_witness_dir(scene.witness_dir()),
        )
        .await
    }

    /// The entry of the ledger's list a record's report carries.
    fn awaiting_of(record: &AttentionRecordReport) -> &AttentionRecordAwaitingReconciliation {
        record
            .awaiting
            .as_ref()
            .expect("the record as the ledger's list carried it")
    }

    /// EVERY RECORD THAT AWAITS A RECONCILIATION IS LISTED WITH WHY, THEN
    /// RECONCILED BY ONE RUN. After the host opted in on a store that held
    /// goals, `--all-awaiting` lists exactly what the ledger's read returns:
    /// each older binding with the three values its reconciliation names and
    /// why it awaits, and not the goal created after the ledger. The listing
    /// changes no byte of the store and says what the act asserts. With the
    /// operator's principal and reason one run reconciles each record by an act
    /// of its own; a run after it finds none.
    #[tokio::test]
    async fn every_record_that_awaits_is_listed_with_why_then_reconciled_by_one_run() {
        let scene = Scene::new();
        let older = scene
            .host_with_older_goals(&["first", "second", "third"])
            .await;
        {
            let host = scene.host();
            start(&host).await;
            goal(&host, "created after the ledger").await;
        }
        let realm = older[0].1.work_ref.realm_id.clone();
        let bytes = scene.store_bytes();

        let report = listed(&scene, &realm).await;
        assert!(!report.refused(), "{report:?}");
        assert!(!report.apply);
        assert_eq!(
            report.selection,
            AttentionReconcileSelection::AllAwaiting {
                unreachable_rows: Some(0)
            }
        );
        let mut expected = older
            .iter()
            .map(|(item, binding)| {
                (
                    binding.binding_id.as_str().to_string(),
                    binding.machine_state.revision,
                    item.revision,
                )
            })
            .collect::<Vec<_>>();
        expected.sort();
        let named = report
            .records
            .iter()
            .map(|record| {
                let entry = awaiting_of(record);
                assert_eq!(entry.starts, 0);
                assert_eq!(entry.record, AttentionWeighingRecordValue::Unresolved);
                assert_eq!((entry.record_epoch, entry.ledger_epoch), (1, 1));
                assert_eq!(entry.verdict, AttentionWeighingVerdictValue::Unresolved);
                assert!(record.before.is_none());
                assert!(!record.reconciled && !record.not_attempted);
                (
                    record.binding.clone(),
                    entry.binding_revision,
                    entry.item_revision,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(named, expected, "the three older bindings and no other");
        assert_eq!(scene.store_bytes(), bytes, "the listing wrote nothing");

        let text = attention_reconcile_text(&report);
        assert!(
            text.contains("(dry-run) of every record that awaits one"),
            "{text}"
        );
        assert!(
            text.contains("3 record(s) await a reconciliation"),
            "{text}"
        );
        for (binding, binding_revision, item_revision) in &expected {
            assert!(
            text.contains(&format!(
                "binding {binding}: starts 0, binding revision {binding_revision}, item revision \
                 {item_revision}"
            )),
            "{text}"
        );
        }
        assert!(
            text.contains(
                "awaits: record unresolved of epoch 1, ledger epoch 1, verdict unresolved"
            ),
            "{text}"
        );
        assert!(text.contains("nothing was written (dry run)"), "{text}");
        assert!(
            text.contains("a turn is owed from the item's next write"),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "--all-awaiting --witness-dir {} --principal <who> --reason <why> --apply",
                scene.witness_dir().display()
            )),
            "{text}"
        );
        assert!(!text.contains("reconciled:"), "{text}");
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(json["selection"]["kind"], "all_awaiting");
        assert_eq!(json["selection"]["unreachable_rows"], 0);
        assert_eq!(json["records"][0]["awaiting"]["record"], "unresolved");
        assert_eq!(json["records"][0]["awaiting"]["verdict"], "unresolved");
        assert!(json["records"][0]["before"].is_null());

        let applied = reconciled_all(&scene, &realm).await;
        assert!(!applied.refused(), "{applied:?}");
        assert!(applied.apply);
        assert_eq!(applied.records.len(), 3);
        for record in &applied.records {
            assert!(record.reconciled, "{record:?}");
            let (item, _) = older
                .iter()
                .find(|(_, binding)| binding.binding_id.as_str() == record.binding)
                .expect("one of the older bindings");
            assert_eq!(
                record.reconciled_as,
                Some(AttentionReconciledRecord {
                    record: AttentionWeighingRecordValue::Baselined,
                    item_revision: item.revision,
                    starts: 0,
                })
            );
        }
        let text = attention_reconcile_text(&applied);
        assert!(text.contains("reconciled 3 of 3 record(s)"), "{text}");
        assert!(!text.contains("STOPPED"), "{text}");
        let (item, binding) = &older[0];
        let shown = scene.shown(binding).await;
        assert_eq!(before_row(only(&shown)), reconciled_row(item));

        let again = reconciled_all(&scene, &realm).await;
        assert!(!again.refused(), "{again:?}");
        assert!(again.records.is_empty(), "{:?}", again.records);
        assert!(
            attention_reconcile_text(&again).contains("0 record(s) await a reconciliation"),
            "{}",
            attention_reconcile_text(&again)
        );
    }

    /// AFTER A DECLARED RESTORE EVERY RECORD AWAITS, WHATEVER IT READS. Once
    /// the restore is declared with the witness, the ledger lists every record
    /// of the earlier epoch, the reconciled ones and the one the ledger began
    /// itself alike, and says why: the record is of an older epoch than the ledger's. One run
    /// carries each into the ledger's epoch.
    #[tokio::test]
    async fn after_a_declared_restore_every_record_awaits_whatever_it_reads() {
        let scene = Scene::new();
        let older = scene.host_with_older_goals(&["first", "second"]).await;
        {
            let host = scene.host();
            start(&host).await;
            goal(&host, "created after the ledger").await;
        }
        let realm = older[0].1.work_ref.realm_id.clone();
        assert!(!reconciled_all(&scene, &realm).await.refused());
        assert!(listed(&scene, &realm).await.records.is_empty());

        let declared =
            declare_workgraph_restore(scene.state_dir(), Some(scene.witness_dir()), true);
        assert!(
            matches!(
                declared.outcome,
                DeclareRestoreOutcome::Declared {
                    witness: DeclaredWitness::Seated,
                    ..
                }
            ),
            "{declared:?}"
        );

        let report = listed(&scene, &realm).await;
        assert!(!report.refused(), "{report:?}");
        assert_eq!(report.records.len(), 3, "{:?}", report.records);
        for record in &report.records {
            let entry = awaiting_of(record);
            assert_eq!((entry.record_epoch, entry.ledger_epoch), (1, 2));
            assert_eq!(entry.verdict, AttentionWeighingVerdictValue::Untrusted);
        }
        for (_, binding) in &older {
            let entry = report
                .records
                .iter()
                .map(awaiting_of)
                .find(|entry| entry.binding_id == binding.binding_id)
                .expect("a reconciled record of the earlier epoch is listed");
            assert_eq!(entry.record, AttentionWeighingRecordValue::Baselined);
        }
        assert!(
            attention_reconcile_text(&report)
                .contains("awaits: record baselined of epoch 1, ledger epoch 2, verdict untrusted"),
            "{}",
            attention_reconcile_text(&report)
        );

        let applied = reconciled_all(&scene, &realm).await;
        assert!(!applied.refused(), "{applied:?}");
        assert_eq!(
            applied
                .records
                .iter()
                .filter(|record| record.reconciled)
                .count(),
            3
        );
        assert!(listed(&scene, &realm).await.records.is_empty());
    }

    /// A LEDGER THAT IS NOT CARRIED REFUSES THE LIST BEFORE ANY RECORD, WITH THE
    /// OPERATOR'S ORDER. A host that opted in started with its witness directory
    /// and stopped, and the witness file was then lost: the store's ledger is
    /// one no witness carries. Both the listing and the
    /// reconciliation of `--all-awaiting` are then refused as a whole, typed
    /// `continuity_not_carried`, with no record named and no byte written, and
    /// the run says the order: the declared restore with the witness first.
    /// After that restore the same runs list the record and reconcile it.
    #[tokio::test]
    async fn a_ledger_that_is_not_carried_refuses_the_list_before_any_record() {
        let scene = Scene::new();
        let (item, binding) = scene
            .host_with_older_goals(&["the witness was lost"])
            .await
            .remove(0);
        scene.lose_the_witness();
        let realm = binding.work_ref.realm_id.clone();
        let bytes = scene.store_bytes();

        for report in [
            listed(&scene, &realm).await,
            reconciled_all(&scene, &realm).await,
        ] {
            assert_eq!(
                kind(report.refusal.as_ref()),
                Some("continuity_not_carried")
            );
            assert!(report.records.is_empty(), "{:?}", report.records);
            let text = attention_reconcile_text(&report);
            assert!(text.contains("REFUSED (continuity_not_carried)"), "{text}");
            assert!(
                text.contains("declare the restore with the witness first, then reconcile"),
                "{text}"
            );
            assert!(
                text.contains(
                    "run meta_gateway storage-declare-restore with the witness directory first"
                ),
                "{text}"
            );
            assert!(text.contains("nothing was written"), "{text}");
        }
        assert_eq!(scene.store_bytes(), bytes);

        let declared =
            declare_workgraph_restore(scene.state_dir(), Some(scene.witness_dir()), true);
        assert!(
            matches!(declared.outcome, DeclareRestoreOutcome::Declared { .. }),
            "{declared:?}"
        );
        let report = listed(&scene, &realm).await;
        assert!(!report.refused(), "{report:?}");
        assert_eq!(report.records.len(), 1);
        let entry = awaiting_of(&report.records[0]);
        assert_eq!(entry.binding_id, binding.binding_id);
        assert_eq!(entry.item_revision, item.revision);
        assert_eq!(entry.record, AttentionWeighingRecordValue::Unresolved);
        assert_eq!((entry.record_epoch, entry.ledger_epoch), (1, 2));

        let applied = reconciled_all(&scene, &realm).await;
        assert!(!applied.refused(), "{applied:?}");
        assert!(applied.records[0].reconciled);
    }

    /// THE LIST IS GIVEN ONLY THROUGH THE WITNESS. On a ledger the host's
    /// witness is enrolled for, `--all-awaiting` that names no witness directory
    /// is refused as a whole, typed `witness_not_held`, before any record, and
    /// writes nothing.
    #[tokio::test]
    async fn the_list_of_awaiting_records_is_given_only_through_the_witness() {
        let scene = Scene::new();
        let older = scene
            .host_with_older_goals(&["older than the ledger"])
            .await;
        let realm = older[0].1.work_ref.realm_id.clone();
        let bytes = scene.store_bytes();

        for request in [
            AttentionReconcileRequest::show_all_awaiting(scene.state_dir(), &realm),
            AttentionReconcileRequest::reconcile_all_awaiting(
                scene.state_dir(),
                &realm,
                PRINCIPAL,
                REASON,
            ),
        ] {
            let report = reconcile_attention(&request).await;
            assert_eq!(kind(report.refusal.as_ref()), Some("witness_not_held"));
            assert!(report.records.is_empty());
            assert!(
                attention_reconcile_text(&report).contains("REFUSED (witness_not_held)"),
                "{}",
                attention_reconcile_text(&report)
            );
        }
        assert_eq!(scene.store_bytes(), bytes);
    }

    /// A RUN THAT STOPPED SAYS HOW MANY IT RECONCILED AND WHERE IT STOPPED. The
    /// store's run over the ledger's list stops at the first record the
    /// continuity witness refuses (its row is in meerkat-workgraph, on a
    /// witness that can be made to fail). For that answer the report counts the
    /// run as refused, and its text names the record the run stopped at, how
    /// many were reconciled before it and how many were not attempted.
    #[test]
    fn a_run_that_stopped_says_how_many_it_reconciled_and_where_it_stopped() {
        let entry = |binding: &str| AttentionRecordAwaitingReconciliation {
            binding_id: WorkAttentionBindingId::new(binding).expect("a binding id"),
            binding_revision: 1,
            binding_status: WorkAttentionStatus::Active,
            item_id: WorkItemId::new(format!("item_of_{binding}")).expect("an item id"),
            item_revision: 4,
            starts: 0,
            record: AttentionWeighingRecordValue::Unresolved,
            record_epoch: 1,
            ledger_epoch: 1,
            verdict: AttentionWeighingVerdictValue::Unresolved,
        };
        let records = awaiting_reports(
            vec![
                entry("attention_a"),
                entry("attention_b"),
                entry("attention_c"),
                entry("attention_d"),
            ],
            Some(vec![
                AttentionAwaitingRecordOutcome::Reconciled {
                    record: AttentionReconciledRecord {
                        record: AttentionWeighingRecordValue::Baselined,
                        item_revision: 4,
                        starts: 0,
                    },
                },
                AttentionAwaitingRecordOutcome::Refused {
                    refusal: AttentionReconciliationRefusal::ContinuityWitness {
                        detail: "the announcement could not be written".to_string(),
                    },
                },
                AttentionAwaitingRecordOutcome::NotAttempted,
                AttentionAwaitingRecordOutcome::NotAttempted,
            ]),
        );
        assert_eq!(
            records
                .iter()
                .map(|record| (
                    record.reconciled,
                    kind(record.refusal.as_ref()),
                    record.not_attempted
                ))
                .collect::<Vec<_>>(),
            vec![
                (true, None, false),
                (false, Some("continuity_witness"), false),
                (false, None, true),
                (false, None, true),
            ]
        );
        let report = AttentionReconcileReport {
            format: ATTENTION_RECONCILE_FORMAT,
            version: ATTENTION_RECONCILE_VERSION,
            state_dir: PathBuf::from("/state"),
            realm: "mob.ops".to_string(),
            namespace: "default".to_string(),
            witness_dir: Some(PathBuf::from("/witness")),
            selection: AttentionReconcileSelection::AllAwaiting {
                unreachable_rows: Some(2),
            },
            apply: true,
            records,
            refusal: None,
        };
        assert!(report.refused(), "a stopped run exits 1");
        let text = attention_reconcile_text(&report);
        assert!(
            text.contains("4 record(s) await a reconciliation"),
            "{text}"
        );
        assert!(
            text.contains("2 row(s) of the ledger are in no list"),
            "{text}"
        );
        assert!(text.contains("REFUSED (continuity_witness)"), "{text}");
        assert!(
            text.contains("not attempted: the run stopped before this record"),
            "{text}"
        );
        assert!(text.contains("reconciled 1 of 4 record(s)"), "{text}");
        assert!(
            text.contains(
                "the run STOPPED at binding attention_b: 2 record(s) after it were not attempted"
            ),
            "{text}"
        );
    }

    /// THE ARGUMENTS OF THE FORM FOR EVERY RECORD THAT AWAITS. It names no
    /// binding and no record's values: the dry run needs the directory and the
    /// realm, `--apply` the principal and the reason; the witness directory
    /// goes with either.
    #[test]
    fn the_form_for_every_awaiting_record_takes_an_attribution_and_no_values() {
        let base = [
            "--state-dir",
            "/state",
            "--realm",
            "mob.ops",
            "--all-awaiting",
            "--witness-dir",
            "/witness",
        ];

        let parsed = parse_args(&args(&base)).expect("a dry run");
        assert_eq!(
            parsed.request.target,
            Target::AllAwaiting { attribution: None }
        );
        assert_eq!(parsed.request.witness_dir, Some(PathBuf::from("/witness")));

        let mut whole = base.to_vec();
        whole.extend(["--principal", PRINCIPAL, "--reason", REASON, "--apply"]);
        let parsed = parse_args(&args(&whole)).expect("an apply");
        assert_eq!(
            parsed.request.target,
            Target::AllAwaiting {
                attribution: Some(Attribution {
                    principal: PRINCIPAL.to_string(),
                    reason: REASON.to_string(),
                })
            }
        );

        let mut both = base.to_vec();
        both.extend(["--binding", "attention_1"]);
        assert!(usage_error(&both).contains("pass one of them"));
        let mut valued = base.to_vec();
        valued.extend(["--starts", "0"]);
        assert!(usage_error(&valued).contains("the ledger's list carries them for each record"));
        let mut unattributed = base.to_vec();
        unattributed.extend(["--principal", PRINCIPAL, "--apply"]);
        assert!(
            usage_error(&unattributed)
                .contains("--apply with --all-awaiting requires --principal and --reason")
        );
        let mut stray = base.to_vec();
        stray.extend(["--reason", REASON]);
        assert!(usage_error(&stray).contains("pass them with --apply"));
        let mut renamed = base.to_vec();
        renamed.push("--all-unresolved");
        assert!(usage_error(&renamed).contains("unknown argument"));
    }
}
