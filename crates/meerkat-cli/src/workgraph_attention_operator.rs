//! `rkat workgraph attention-declare-restore` and
//! `rkat workgraph attention-reconcile`: the operator's two offline acts on
//! the attention weighing ledger of a realm's WorkGraph store.
//!
//! A host that opted in to the attention ledger
//! (`[tools] workgraph_attention_ledger_enabled`) leaves some records for
//! an explicit, attributed act and resolves none of them by itself: a
//! binding that is older than the ledger, a start whose end nobody
//! recorded, and, after the realm's files were put back from a copy, every
//! earlier record. And a ledger that exists with no continuity witness
//! enrolled for it, or whose files were put back, starts nothing until
//! a restore is declared with the witness directory. These two commands
//! bring those acts to the operator of a Core realm, with the realm's host
//! stopped.
//!
//! Nothing here judges a record or a ledger. Both commands select the
//! realm as every `rkat` command does, refuse while a host holds a lease on
//! it, open the realm's existing store file without creating or migrating
//! anything, take hold of the realm's continuity witness on that handle
//! through the door every operator command uses
//! (`AttentionWitnessPlace::hold_on`, with the realm's directory as the
//! root the witness must lie outside of and the realm id as the store's
//! label, the same three values the host's start names), and hand the
//! operator's statement to the store's own functions:
//! `SqliteWorkGraphStore::declare_attention_ledger_restored`,
//! `attention_ledger_records_awaiting_reconciliation`,
//! `reconcile_attention_ledger_record` and
//! `reconcile_attention_ledger_records_behind_the_boundary`. Every answer
//! is printed as its owner gave it: a refusal of the ledger keeps the kind
//! the store named.
//!
//! Without `--apply` a run writes nothing to the store. A dry run of the
//! declared restore does not take hold of the witness either: it checks
//! only that an apply run could act.

use std::path::{Path, PathBuf};

use meerkat::{
    AttentionAwaitingRecordOutcome, AttentionOperatorReconciliation, AttentionReconciledRecord,
    AttentionReconciliationRefusal, AttentionReconciliationScope,
    AttentionRecordAwaitingReconciliation, AttentionWitnessPlace, SqliteWorkGraphStore,
    WorkAttentionBindingId, WorkNamespace,
};
use serde::Serialize;

/// The file a Core realm keeps its WorkGraph store in, under the realm's
/// directory.
const WORKGRAPH_STORE_FILE: &str = "workgraph.sqlite3";

/// The realm a command acts on, as the command line selected it.
pub(crate) struct OperatorRealm {
    /// The realm's id: the store's label for its continuity witness.
    pub(crate) realm_id: String,
    /// The root the realms live under.
    pub(crate) state_root: PathBuf,
    /// The realm's own directory: the root the witness must lie outside of.
    pub(crate) realm_root: PathBuf,
}

impl OperatorRealm {
    fn store_path(&self) -> PathBuf {
        self.realm_root.join(WORKGRAPH_STORE_FILE)
    }

    /// Why no offline act may run now: a host holds a lease on the realm,
    /// or a lease file cannot be read, so a live host cannot be ruled out.
    async fn live_host(&self) -> anyhow::Result<Option<String>> {
        let leases =
            meerkat_store::inspect_realm_leases_in(&self.state_root, &self.realm_id, false)
                .await
                .map_err(|error| {
                    anyhow::anyhow!(
                        "the leases of realm '{}' could not be read: {error}",
                        self.realm_id
                    )
                })?;
        if let Some(lease) = leases.active.first() {
            return Ok(Some(format!(
                "a host is using realm '{}' ({}, pid {}); stop it first",
                self.realm_id, lease.surface, lease.pid
            )));
        }
        if let Some(path) = leases.unparseable.first() {
            return Ok(Some(format!(
                "a lease of realm '{}' cannot be read ({}), so a live host cannot be ruled out",
                self.realm_id,
                path.display()
            )));
        }
        Ok(None)
    }

    /// The realm's store file, opened as it is, with the realm's witness
    /// in `witness_dir` held on the handle. `Err` is why the ledger was not
    /// asked.
    fn store_with_witness(&self, witness_dir: &Path) -> Result<SqliteWorkGraphStore, String> {
        let store = SqliteWorkGraphStore::open_existing(self.store_path()).map_err(|error| {
            format!(
                "the WorkGraph store {} could not be opened: {error}",
                self.store_path().display()
            )
        })?;
        AttentionWitnessPlace::in_directory(witness_dir, &self.realm_root, self.realm_id.as_str())
            .hold_on(&store)
            .map_err(|reason| {
                format!(
                    "the continuity witness in {} could not be held: {reason}",
                    witness_dir.display()
                )
            })?;
        Ok(store)
    }
}

/// What a run of the declared restore did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum DeclareRestoreOutcome {
    /// The realm holds no WorkGraph store file: nothing to declare.
    NoStore,
    /// A dry run: the realm holds a store file and no host is using it.
    /// Nothing was written and nothing is declared; `--apply` declares.
    WouldDeclare,
    /// The store holds no attention ledger: nothing was written to it.
    NoLedger,
    /// Declared: the ledger's epoch is now `epoch`, and the witness in the
    /// named directory is seated on it. Every record written before this
    /// run starts nothing until it is reconciled.
    Declared { epoch: u64 },
    /// Refused before the ledger was asked: nothing was written to it.
    Refused { reason: String },
    /// The store was asked and answered an error. It raises the epoch
    /// before it seats the witness, so the ledger may hold the raised epoch
    /// with no witness seated; it then starts nothing. Run the command
    /// again.
    Incomplete { reason: String },
}

/// The report of one run of `attention-declare-restore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DeclareRestoreReport {
    pub(crate) realm: String,
    /// The store file the run is about.
    pub(crate) store: PathBuf,
    /// The witness directory the run was given, as given.
    pub(crate) witness_dir: PathBuf,
    /// Whether this was an apply run. A dry run writes nothing.
    pub(crate) applied: bool,
    pub(crate) outcome: DeclareRestoreOutcome,
}

impl DeclareRestoreReport {
    /// Whether the run did not do what it was asked.
    pub(crate) fn failed(&self) -> bool {
        matches!(
            self.outcome,
            DeclareRestoreOutcome::Refused { .. } | DeclareRestoreOutcome::Incomplete { .. }
        )
    }

    pub(crate) fn text(&self) -> String {
        let store = self.store.display();
        match &self.outcome {
            DeclareRestoreOutcome::NoStore => {
                format!("realm '{}' holds no WorkGraph store ({store})", self.realm)
            }
            DeclareRestoreOutcome::WouldDeclare => format!(
                "dry run: {store} would be declared restored; nothing was written, and \
                 nothing is declared without --apply"
            ),
            DeclareRestoreOutcome::NoLedger => {
                format!("{store} holds no attention ledger; nothing was written")
            }
            DeclareRestoreOutcome::Declared { epoch } => format!(
                "declared: the attention ledger of {store} is at epoch {epoch} and the witness \
                 in {} is seated on it; every earlier record waits for its reconciliation",
                self.witness_dir.display()
            ),
            DeclareRestoreOutcome::Refused { reason } => format!("refused: {reason}"),
            DeclareRestoreOutcome::Incomplete { reason } => {
                format!("incomplete: {reason}; run the command again")
            }
        }
    }
}

/// Declare that the WorkGraph store of `realm` was put back from an older
/// copy, or open a ledger that has no witness enrolled: the store's own
/// declared restore, with the witness in `witness_dir` held on the handle
/// so the declaration seats it.
pub(crate) async fn declare_restore(
    realm: &OperatorRealm,
    witness_dir: &Path,
    apply: bool,
) -> anyhow::Result<DeclareRestoreReport> {
    let report = |outcome| DeclareRestoreReport {
        realm: realm.realm_id.clone(),
        store: realm.store_path(),
        witness_dir: witness_dir.to_path_buf(),
        applied: apply,
        outcome,
    };
    if !realm.store_path().is_file() {
        return Ok(report(DeclareRestoreOutcome::NoStore));
    }
    if let Some(reason) = realm.live_host().await? {
        return Ok(report(DeclareRestoreOutcome::Refused { reason }));
    }
    if !apply {
        return Ok(report(DeclareRestoreOutcome::WouldDeclare));
    }
    let store = match realm.store_with_witness(witness_dir) {
        Ok(store) => store,
        Err(reason) => return Ok(report(DeclareRestoreOutcome::Refused { reason })),
    };
    Ok(report(match store.declare_attention_ledger_restored() {
        Ok(Some(epoch)) => DeclareRestoreOutcome::Declared { epoch },
        Ok(None) => DeclareRestoreOutcome::NoLedger,
        Err(error) => DeclareRestoreOutcome::Incomplete {
            reason: format!("the store did not complete the declaration: {error}"),
        },
    }))
}

/// Which records a run of `attention-reconcile` is about.
pub(crate) enum ReconcileSelection {
    /// One record, which the operator names and judges.
    Binding(WorkAttentionBindingId),
    /// Every record of the realm and namespace that awaits a reconciliation
    /// behind a boundary, as the ledger itself lists them.
    AllAwaiting,
}

/// What the operator states for an apply run.
pub(crate) struct ReconcileStatement {
    /// The record's start count, the binding's revision and the item's
    /// revision as the operator read them. Named for one record; a run over
    /// the awaiting records takes each record's own values from the
    /// ledger's list.
    pub(crate) read: Option<(u64, u64, u64)>,
    pub(crate) principal: String,
    pub(crate) reason: String,
}

/// One record of a run over the awaiting records, with what became of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct AwaitingRecordReport {
    pub(crate) binding_id: WorkAttentionBindingId,
    #[serde(flatten)]
    pub(crate) outcome: AttentionAwaitingRecordOutcome,
}

/// What a run of `attention-reconcile` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ReconcileOutcome {
    /// The realm holds no WorkGraph store file.
    NoStore,
    /// Refused before the ledger was asked: nothing was written to it.
    Refused { reason: String },
    /// The ledger refused, by the kind its owner gave the refusal. Nothing
    /// was written for it.
    LedgerRefused {
        refusal: AttentionReconciliationRefusal,
    },
    /// A dry run: the records that await a reconciliation, as the ledger
    /// reads them. For one named binding the list holds that record, or is
    /// empty when the record takes no reconciliation as it stands.
    Awaiting {
        records: Vec<AttentionRecordAwaitingReconciliation>,
    },
    /// The named record was reconciled; `record` is the record after.
    Reconciled { record: AttentionReconciledRecord },
    /// A run over the awaiting records: one outcome for each, in the
    /// ledger's order.
    ReconciledAwaiting { records: Vec<AwaitingRecordReport> },
}

/// The report of one run of `attention-reconcile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ReconcileReport {
    pub(crate) realm: String,
    /// The WorkGraph realm the records are in: the host's own realm, or a
    /// mob's.
    pub(crate) work_realm: String,
    pub(crate) namespace: WorkNamespace,
    pub(crate) store: PathBuf,
    pub(crate) applied: bool,
    pub(crate) outcome: ReconcileOutcome,
}

impl ReconcileReport {
    /// Whether the run did not do what it was asked: it was refused, or a
    /// record of an apply run was not reconciled.
    pub(crate) fn failed(&self) -> bool {
        match &self.outcome {
            ReconcileOutcome::Refused { .. } | ReconcileOutcome::LedgerRefused { .. } => true,
            ReconcileOutcome::ReconciledAwaiting { records } => records.iter().any(|record| {
                !matches!(
                    record.outcome,
                    AttentionAwaitingRecordOutcome::Reconciled { .. }
                )
            }),
            ReconcileOutcome::NoStore
            | ReconcileOutcome::Awaiting { .. }
            | ReconcileOutcome::Reconciled { .. } => false,
        }
    }

    pub(crate) fn text(&self) -> String {
        let place = format!(
            "realm '{}', namespace '{}'",
            self.work_realm, self.namespace
        );
        match &self.outcome {
            ReconcileOutcome::NoStore => format!(
                "realm '{}' holds no WorkGraph store ({})",
                self.realm,
                self.store.display()
            ),
            ReconcileOutcome::Refused { reason } => format!("refused: {reason}"),
            ReconcileOutcome::LedgerRefused { refusal } => {
                format!("refused by the ledger ({}): {refusal:?}", refusal.kind())
            }
            ReconcileOutcome::Awaiting { records } if records.is_empty() => {
                format!("dry run: no record of {place} awaits a reconciliation here")
            }
            ReconcileOutcome::Awaiting { records } => {
                let mut text = format!(
                    "dry run: {} record(s) of {place} await a reconciliation; nothing was \
                     written\n",
                    records.len()
                );
                for record in records {
                    text.push_str(&format!(
                        "  {}  record {:?}, starts {}, binding revision {}, item revision {} \
                         (record epoch {}, ledger epoch {})\n",
                        record.binding_id,
                        record.record,
                        record.starts,
                        record.binding_revision,
                        record.item_revision,
                        record.record_epoch,
                        record.ledger_epoch
                    ));
                }
                text.push_str(
                    "a reconciliation leaves a record baselined at its item's revision as it \
                     is then: nothing is owed for the work already there, and a turn is owed \
                     from the item's next write",
                );
                text
            }
            ReconcileOutcome::Reconciled { record } => format!(
                "reconciled: the record is {:?} at item revision {}, starts {}",
                record.record, record.item_revision, record.starts
            ),
            ReconcileOutcome::ReconciledAwaiting { records } => {
                let mut text = String::new();
                for record in records {
                    let line = match &record.outcome {
                        AttentionAwaitingRecordOutcome::Reconciled { record: after } => format!(
                            "reconciled: {:?} at item revision {}, starts {}",
                            after.record, after.item_revision, after.starts
                        ),
                        AttentionAwaitingRecordOutcome::Refused { refusal } => {
                            format!("refused by the ledger ({}): {refusal:?}", refusal.kind())
                        }
                        AttentionAwaitingRecordOutcome::NotAttempted => {
                            "not attempted: the run stopped before it".to_string()
                        }
                    };
                    text.push_str(&format!("  {}  {line}\n", record.binding_id));
                }
                text.push_str(&format!("{} record(s) of {place}", records.len()));
                text
            }
        }
    }
}

/// Reconcile attention weighing records of `realm`'s WorkGraph store, in
/// the WorkGraph realm `work_realm` and `namespace`: the store's own
/// reconciliation, through a handle that holds the realm's witness.
///
/// Without a statement the run is a dry run: it lists what the ledger's own
/// read returns and writes nothing. The statement of an apply run is the
/// operator's and nothing in it is filled in here: one named record needs
/// what the operator read (`read`), and a run over the awaiting records
/// takes each record's values from the list the ledger returned.
pub(crate) async fn reconcile(
    realm: &OperatorRealm,
    work_realm: &str,
    namespace: &WorkNamespace,
    witness_dir: &Path,
    selection: ReconcileSelection,
    statement: Option<ReconcileStatement>,
) -> anyhow::Result<ReconcileReport> {
    let report = |outcome| ReconcileReport {
        realm: realm.realm_id.clone(),
        work_realm: work_realm.to_string(),
        namespace: namespace.clone(),
        store: realm.store_path(),
        applied: statement.is_some(),
        outcome,
    };
    if !realm.store_path().is_file() {
        return Ok(report(ReconcileOutcome::NoStore));
    }
    if let Some(reason) = realm.live_host().await? {
        return Ok(report(ReconcileOutcome::Refused { reason }));
    }
    let store = match realm.store_with_witness(witness_dir) {
        Ok(store) => store,
        Err(reason) => return Ok(report(ReconcileOutcome::Refused { reason })),
    };
    let outcome = match (&selection, &statement) {
        (ReconcileSelection::Binding(binding_id), None) => {
            match store.attention_ledger_records_awaiting_reconciliation(
                work_realm,
                namespace,
                AttentionReconciliationScope::NamedRecord,
            ) {
                Ok(records) => ReconcileOutcome::Awaiting {
                    records: records
                        .into_iter()
                        .filter(|record| &record.binding_id == binding_id)
                        .collect(),
                },
                Err(refusal) => ReconcileOutcome::LedgerRefused { refusal },
            }
        }
        (ReconcileSelection::Binding(binding_id), Some(statement)) => {
            let Some((starts, binding_revision, item_revision)) = statement.read else {
                anyhow::bail!(
                    "reconciling one record needs what you read: --starts, --binding-revision \
                     and --item-revision"
                );
            };
            let act = AttentionOperatorReconciliation {
                scope: AttentionReconciliationScope::NamedRecord,
                binding_revision,
                item_revision,
                starts,
                principal: statement.principal.clone(),
                reason: statement.reason.clone(),
            };
            match store.reconcile_attention_ledger_record(work_realm, namespace, binding_id, &act) {
                Ok(record) => ReconcileOutcome::Reconciled { record },
                Err(refusal) => ReconcileOutcome::LedgerRefused { refusal },
            }
        }
        (ReconcileSelection::AllAwaiting, statement) => {
            match store.attention_ledger_records_awaiting_reconciliation(
                work_realm,
                namespace,
                AttentionReconciliationScope::RecordsBehindTheBoundary,
            ) {
                Err(refusal) => ReconcileOutcome::LedgerRefused { refusal },
                Ok(records) => match statement {
                    None => ReconcileOutcome::Awaiting { records },
                    Some(statement) => {
                        let outcomes = store
                            .reconcile_attention_ledger_records_behind_the_boundary(
                                work_realm,
                                namespace,
                                &records,
                                &statement.principal,
                                &statement.reason,
                            );
                        ReconcileOutcome::ReconciledAwaiting {
                            records: records
                                .into_iter()
                                .zip(outcomes)
                                .map(|(record, outcome)| AwaitingRecordReport {
                                    binding_id: record.binding_id,
                                    outcome,
                                })
                                .collect(),
                        }
                    }
                },
            }
        }
    };
    Ok(report(outcome))
}
