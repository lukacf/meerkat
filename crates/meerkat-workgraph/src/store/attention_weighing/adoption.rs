//! The weighing ledger for a store that existed before it.
//!
//! A store written before the ledger holds bindings and no ledger, and a
//! store that has the ledger can hold bindings with no row (a binding made by
//! a binary that does not know the ledger). A run gives such a store the
//! ledger and gives every binding without a row a first record, and that
//! record is always "unresolved": nothing about a binding that was never
//! recorded is evidence that no start was attempted for it, so it is never
//! baselined. Only an attributed reconciliation leaves "unresolved". A turn
//! is started for none of them, nothing is replayed, and no binding is made
//! eligible by a run.
//!
//! The machine writes each record: its own `InitializeAttentionWeighing`
//! with the origin `EarlierStartUnresolved`, which it takes in every phase,
//! so a paused, a superseded and a stopped binding are recorded like an
//! Active one. The released prune can remove a superseded or stopped binding
//! afterwards; it leaves the ledger's rows, so a later binding of the item
//! still reads the removed binding's unresolved row.
//!
//! A binding that cannot be given a first record stops no other binding: one
//! whose stored form does not decode, one stored under a key it does not
//! name, one whose item the store does not hold and one the machine refuses
//! stay without a row, and a warning names each, at every run. Without a row
//! a binding starts nothing, and a later binding of its item begins
//! unresolved by the rule of the creating acts.
//!
//! A run is the durable store's. It has three steps:
//!
//! 1. A read, on a read-only connection: the ledger's head and the bindings
//!    that have no row. A ledger of a version this binary does not know and
//!    a head that cannot be read end the run with that answer. A store that
//!    has the ledger and no binding a run could record is done here: the run
//!    took no write lock and wrote nothing. That is every store a run has
//!    been through, also one that holds bindings it cannot record.
//! 2. The ledger's own creation call, which is a transaction of its own and
//!    changes nothing when the ledger is there. The creation enrolls the
//!    continuity witness the store holds, and records the items older than
//!    the ledger. A store that holds no witness gets a ledger that is
//!    closed: its records are written all the same, and nothing starts
//!    until a declared restore. So a host hands the store its witness
//!    before its start reaches a run.
//! 3. One transaction that reads the bindings without a row again and writes
//!    every first row or none.
//!
//! What a reader finds at each point a run can stop:
//!
//! - The run never ran, or stopped in step 1: the store is as it was. With
//!   no ledger, every weighing call answers `AttentionLedgerError::NoLedger`
//!   and no creating act writes a row.
//! - The run stopped after step 2, or step 3 failed: the store has the
//!   ledger and none of that run's rows. Each binding it would have
//!   recorded has no record, so a decision answers `NoRecord` (or that the
//!   store's witness does not carry the ledger) and a mark and a completion
//!   are refused; a binding created beside one, or as its
//!   replacement, begins unresolved, because the creating acts read "a
//!   binding of the item has no row" (`origin_for_new_binding`). The next
//!   run records them.
//! - Step 3 committed: every binding it could record is unresolved.
//!
//! No point leaves some of a run's rows without the others.
//!
//! What a run does not write, and who does. An item that is older than the
//! ledger and has no binding left has nothing for a run to record. The
//! ledger's creation records the id of every item that exists then, in its
//! own transaction, and the creating acts give a binding made later on such
//! an item an unresolved first record; an item made after the ledger begins
//! baselined. So the boundary stands from the ledger's creation on, at
//! every stopping point above. A goal that re-creates an older one (Meta's
//! realm migration at bootstrap) is made through
//! `WorkGraphService::recreate_goal`, whose first record is unresolved
//! where a ledger exists; made before the ledger exists it is a binding
//! without a record, which the run records. A host's start places the run
//! after that migration.
//!
//! One thing calls a run: a host's start. The host-start seam
//! (`crate::attention_ledger_opt_in`) hands the host's opt-in to
//! `adopt_attention_weighing_ledger_at_host_start`. For a host that did not
//! opt in it returns before the file is read, so that host's store is left
//! exactly as it was. For a host that opted in it makes a run at every
//! start: the first one records the bindings, and every later one only
//! reads. A run that cannot finish is a warning and never a failed start;
//! the store is then at one of the points above, and each of them starts
//! nothing.
//!
//! What the caller must hold. A run writes into the store it is handed, and
//! the ledger it creates stays: from then on the creating acts of every
//! later host of that store write first rows, opted in or not, because they
//! act on the ledger's presence. So a launch that must act nowhere (a
//! candidate launch, which boots on the directory production is promoted
//! onto) must not reach the host-start seam at all. The entry cannot tell
//! such a launch from the one that speaks for the store; the caller gates.
//!
//! The memory store has no run. Nothing gives a memory store a ledger
//! outside the ledger's own rows, and an ephemeral launch is opted out.
//!
//! What a run never does: touch a binding that has a row, whatever that
//! row's epoch or record and whether or not it can be read; write the
//! ledger's head; write a WorkGraph table or event. A second run therefore
//! writes nothing, and a run after a declared restore leaves the rows of the
//! earlier epoch in that epoch.

#![cfg(not(target_arch = "wasm32"))]

use chrono::{DateTime, Utc};
use rusqlite::{Connection, TransactionBehavior};

use super::super::{SqliteWorkGraphStore, select_item};
use super::{
    AttentionFirstRecord, AttentionLedgerCreation, AttentionLedgerError, LedgerHead, attention_dsl,
    first_ledger_row, ledger_head, ledger_store_error, mint_first_record, write_ledger_row,
};
use crate::AttentionLedgerOptIn;
use crate::types::{WorkAttentionBinding, WorkItem};

/// What one run did with the bindings that had no row. A binding that had a
/// row is not read and not counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AttentionLedgerAdoption {
    /// Bindings this run gave an unresolved first record.
    pub(crate) adopted: usize,
    /// Bindings that could not be given a first record: the stored binding
    /// does not decode, the store does not hold its item, or the machine
    /// refused. They still have no row.
    pub(crate) unrecordable: usize,
}

/// One reading of a store's bindings without a row: the first record of
/// every binding that takes one, and the others with the reason each is
/// left.
#[derive(Debug, Default)]
struct AdoptionPlan {
    first_records: Vec<(WorkAttentionBinding, AttentionFirstRecord)>,
    left: Vec<(String, String)>,
}

impl AdoptionPlan {
    /// The first record of one binding that has no row: the machine's own
    /// initialization as unresolved, never baselined, whatever the binding's
    /// phase.
    fn record(&mut self, binding: WorkAttentionBinding, item: &WorkItem) {
        match mint_first_record(
            &binding,
            item.revision,
            attention_dsl::AttentionWeighingOrigin::EarlierStartUnresolved,
        ) {
            Ok(first) => self.first_records.push((binding, first)),
            Err(error) => self.leave(binding.binding_id.as_str(), &error.to_string()),
        }
    }

    /// A binding that cannot be given a first record: it stays without a
    /// row, and the run goes on.
    fn leave(&mut self, binding_id: &str, why: &str) {
        self.left.push((binding_id.to_string(), why.to_string()));
    }

    /// Name every binding this reading leaves without a row.
    fn warn_of_the_left(&self) {
        for (binding_id, why) in &self.left {
            tracing::warn!(
                binding_id = %binding_id,
                reason = %why,
                "attention binding has no weighing record and cannot be given one; it stays without a row and starts nothing"
            );
        }
    }

    fn report(&self) -> AttentionLedgerAdoption {
        AttentionLedgerAdoption {
            adopted: self.first_records.len(),
            unrecordable: self.left.len(),
        }
    }
}

/// The ledger's epoch as a run reads it, `None` while the file has no
/// ledger. A ledger of a version this binary does not know and a head that
/// cannot be read end the run with that answer: this binary writes neither.
/// A ledger of an earlier version is answered as that: the run's creation
/// call migrates it, so only the step before that call meets it, and it
/// goes on (see `read_a_store_that_is_done`).
fn ledger_epoch_for_a_run(conn: &Connection) -> Result<Option<u64>, AttentionLedgerError> {
    match ledger_head(conn) {
        LedgerHead::Absent => Ok(None),
        LedgerHead::Current { epoch } => Ok(Some(epoch)),
        LedgerHead::UnknownVersion { version } => {
            Err(AttentionLedgerError::UnknownLedgerVersion { version })
        }
        LedgerHead::Earlier { version } => {
            Err(AttentionLedgerError::EarlierLedgerVersion { version })
        }
        LedgerHead::Unreadable { detail } => Err(ledger_store_error(format!(
            "the weighing ledger's head cannot be read: {detail}"
        ))
        .into()),
    }
}

/// The bindings of a file that has the ledger and that have no ledger row,
/// by their stored keys, found through the ledger's primary key. Only they
/// are read: a binding that has a row is never decoded.
const BINDINGS_WITHOUT_A_ROW: &str =
    "SELECT a.realm_id, a.namespace, a.binding_id, a.attention_json
       FROM workgraph_attention a
      WHERE NOT EXISTS (
            SELECT 1 FROM workgraph_attention_weighing w
             WHERE w.realm_id = a.realm_id AND w.namespace = a.namespace
               AND w.binding_id = a.binding_id)
      ORDER BY a.realm_id ASC, a.namespace ASC, a.binding_id ASC";

/// Read the bindings without a row of a file that has the ledger, and what a
/// run would do with each. Nothing is written.
fn read_plan(conn: &Connection) -> Result<AdoptionPlan, AttentionLedgerError> {
    let mut plan = AdoptionPlan::default();
    let mut statement = conn
        .prepare(BINDINGS_WITHOUT_A_ROW)
        .map_err(ledger_store_error)?;
    let mut stored = statement.query([]).map_err(ledger_store_error)?;
    while let Some(row) = stored.next().map_err(ledger_store_error)? {
        let realm_id: String = row.get(0).map_err(ledger_store_error)?;
        let namespace: String = row.get(1).map_err(ledger_store_error)?;
        let binding_id: String = row.get(2).map_err(ledger_store_error)?;
        let decoded = row
            .get_ref(3)
            .map_err(ledger_store_error)?
            .as_str()
            .ok()
            .and_then(|json| serde_json::from_str::<WorkAttentionBinding>(json).ok());
        let Some(binding) = decoded else {
            plan.leave(&binding_id, "the stored binding does not decode");
            continue;
        };
        let work_ref = &binding.work_ref;
        // The row is written under the binding's own keys. A binding
        // stored under other keys would never be found recorded.
        if work_ref.realm_id != realm_id
            || work_ref.namespace.as_str() != namespace
            || binding.binding_id.as_str() != binding_id
        {
            plan.leave(
                &binding_id,
                "the binding is stored under keys it does not name",
            );
            continue;
        }
        match select_item(
            conn,
            &work_ref.realm_id,
            &work_ref.namespace,
            &work_ref.item_id,
        ) {
            Ok(Some(item)) => plan.record(binding, &item),
            Ok(None) => plan.leave(&binding_id, "the store does not hold its item"),
            Err(error) => plan.leave(&binding_id, &error.to_string()),
        }
    }
    Ok(plan)
}

/// Step 1 over one read-only connection: the reading of a store a run has
/// nothing to write into, or `None` when the run has work (the file has no
/// ledger yet, holds a ledger of an earlier version that the creation call
/// migrates, or holds a binding the run can record).
fn read_a_store_that_is_done(
    conn: &Connection,
) -> Result<Option<AdoptionPlan>, AttentionLedgerError> {
    match ledger_epoch_for_a_run(conn) {
        Ok(Some(_)) => {}
        Ok(None) | Err(AttentionLedgerError::EarlierLedgerVersion { .. }) => return Ok(None),
        Err(refusal) => return Err(refusal),
    }
    let plan = read_plan(conn)?;
    Ok(plan.first_records.is_empty().then_some(plan))
}

/// Step 3 over one connection: read the bindings without a row and write the
/// first row of each that takes one. The caller's transaction makes the rows
/// all or none.
fn adopt_rows_in(
    conn: &Connection,
    now: DateTime<Utc>,
) -> Result<AttentionLedgerAdoption, AttentionLedgerError> {
    let ledger_epoch = ledger_epoch_for_a_run(conn)?.ok_or(AttentionLedgerError::NoLedger)?;
    let plan = read_plan(conn)?;
    for (binding, first) in &plan.first_records {
        let work_ref = &binding.work_ref;
        let row = first_ledger_row(binding, *first, ledger_epoch)?;
        write_ledger_row(
            conn,
            &work_ref.realm_id,
            &work_ref.namespace,
            binding.binding_id.as_str(),
            &row,
            None,
            now,
        )?;
    }
    plan.warn_of_the_left();
    Ok(plan.report())
}

impl SqliteWorkGraphStore {
    /// Give this store's file its weighing ledger and give every binding
    /// without a row an unresolved first record.
    pub(crate) fn adopt_attention_weighing_ledger(
        &self,
    ) -> Result<AttentionLedgerAdoption, AttentionLedgerError> {
        if let Some(done) = self.with_observation(|conn| Ok(read_a_store_that_is_done(conn)))?? {
            done.warn_of_the_left();
            return Ok(done.report());
        }
        if let AttentionLedgerCreation::CreatedClosed { witness_refusal } =
            self.ensure_attention_weighing_ledger()?
        {
            tracing::warn!(
                witness_refusal = ?witness_refusal,
                "attention weighing ledger: created closed, with no continuity witness enrolled for it; it starts nothing until a declared restore"
            );
        }
        self.adopt_attention_weighing_rows()
    }

    /// The store's step of a host's start, with the host's opt-in as the
    /// host-start seam hands it over. A host that did not opt in: nothing
    /// is read and nothing is written. A host that opted in: one run, at
    /// every start. It never fails a start: a run that cannot finish is a
    /// warning, and the store is then at one of the stopping points the
    /// module's head lists, each of which starts nothing.
    pub(crate) fn adopt_attention_weighing_ledger_at_host_start(
        &self,
        opt_in: AttentionLedgerOptIn,
    ) {
        match opt_in {
            AttentionLedgerOptIn::OptedOut => {}
            AttentionLedgerOptIn::OptedIn => match self.adopt_attention_weighing_ledger() {
                Ok(adoption) => {
                    if adoption.adopted > 0 {
                        tracing::info!(
                            adopted = adoption.adopted,
                            unrecordable = adoption.unrecordable,
                            "attention weighing ledger: bindings without a record were recorded unresolved at host start"
                        );
                    }
                }
                Err(error) => tracing::warn!(
                    error = ?error,
                    "attention weighing ledger: the host start could not record the bindings without a record; they start nothing"
                ),
            },
        }
    }

    /// Step 3 over the durable store: one transaction that takes the write
    /// lock first, and commits only when every row was written.
    fn adopt_attention_weighing_rows(
        &self,
    ) -> Result<AttentionLedgerAdoption, AttentionLedgerError> {
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(ledger_store_error)?;
            let adoption = adopt_rows_in(&tx, Utc::now());
            if adoption.is_ok() {
                tx.commit().map_err(ledger_store_error)?;
            }
            Ok(adoption)
        })?
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use chrono::Utc;

    use super::super::{
        AttentionLedgerError, AttentionLedgerRow, AttentionReconciliation,
        AttentionTurnStartDecision, AttentionTurnStartOffer, AttentionWeighing, attention_dsl,
    };
    use super::AttentionLedgerAdoption;
    use crate::store::KeptWitness;
    use crate::{
        AttentionBindingRequest, AttentionDelegatedAuthority, AttentionLedgerHost,
        AttentionLedgerOptIn, AttentionListRequest, AttentionPauseRequest,
        AttentionProjectionPolicy, AttentionPruneRequest, AttentionResumeRequest,
        BreakGlassAttentionReassignRequest, ClaimWorkItemRequest, CloseWorkItemRequest,
        CreateWorkItemRequest, GoalAttentionTarget, GoalBindExistingRequest, GoalCreateRequest,
        ReleaseWorkItemRequest, SqliteWorkGraphStore, UpdateWorkItemRequest, WorkAttentionBinding,
        WorkAttentionMode, WorkAttentionStatus, WorkCompletionPolicy, WorkGraphService, WorkItem,
        WorkNamespace, WorkOwner, WorkStatus,
    };

    fn session_target() -> GoalAttentionTarget {
        GoalAttentionTarget::Session {
            session_id: meerkat_core::SessionId::new(),
        }
    }

    fn unresolved() -> AttentionWeighing {
        AttentionWeighing {
            record: attention_dsl::AttentionWeighingRecord::Unresolved,
            ..Default::default()
        }
    }

    fn baselined_at(revision: u64) -> AttentionWeighing {
        AttentionWeighing {
            record: attention_dsl::AttentionWeighingRecord::Baselined,
            weighed_item_revision: revision,
            ..Default::default()
        }
    }

    /// The store answered with the machine's refusal of the input.
    fn machine_refused(answer: &Result<AttentionWeighing, AttentionLedgerError>) -> bool {
        matches!(answer, Err(AttentionLedgerError::Refused { .. }))
    }

    /// A start offer with the host's switch on.
    fn offer(binding: &WorkAttentionBinding, item: &WorkItem) -> AttentionTurnStartOffer {
        AttentionTurnStartOffer {
            expected_binding_revision: binding.machine_state.revision,
            projected_item_revision: item.revision,
            offered_starts: 0,
            handover_target: "the member's session".to_string(),
            turn_starts_enabled: true,
        }
    }

    // --- what the rows do through the service ---

    async fn goal(service: &WorkGraphService, title: &str) -> (WorkItem, WorkAttentionBinding) {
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
                not_before: None,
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

    async fn current(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
        service
            .get(None, None, item.id.clone())
            .await
            .expect("item")
    }

    /// Bind the item once more, to a target of its own.
    async fn bind(service: &WorkGraphService, item: &WorkItem) -> WorkAttentionBinding {
        let item = current(service, item).await;
        // Bound by its own target: see `goal`.
        let target = session_target();
        service
            .as_the_target_of(&target)
            .bind_goal_attention(GoalBindExistingRequest {
                item_id: item.id.clone(),
                expected_item_revision: item.revision,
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

    /// The break-glass reassign: the replaced binding and its replacement.
    async fn reassign(
        service: &WorkGraphService,
        binding: &WorkAttentionBinding,
    ) -> (WorkAttentionBinding, WorkAttentionBinding) {
        // Reassigned by the replacement's own target: see `goal`.
        let target = session_target();
        let reassigned = service
            .as_the_target_of(&target)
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

    /// A write that raises the item's revision.
    async fn move_item(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
        let item = current(service, item).await;
        let moved = service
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
                external_refs: Vec::new(),
            })
            .await
            .expect("update");
        assert!(
            moved.revision > item.revision,
            "the write raises the revision"
        );
        moved
    }

    /// Claim the item under the binding's own target.
    async fn claim_for(
        service: &WorkGraphService,
        item: &WorkItem,
        binding: &WorkAttentionBinding,
    ) -> WorkItem {
        let item = current(service, item).await;
        service
            .claim(ClaimWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                owner: WorkOwner::new(binding.target.owner_key().expect("target key")),
                lease_seconds: Some(3600),
                lease_expires_at: None,
            })
            .await
            .expect("claim")
    }

    async fn release(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
        let item = current(service, item).await;
        service
            .release(ReleaseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
            })
            .await
            .expect("release")
    }

    /// An item with no binding.
    async fn plain_item(service: &WorkGraphService, title: &str) -> WorkItem {
        service
            .create(CreateWorkItemRequest {
                title: title.to_string(),
                ..Default::default()
            })
            .await
            .expect("create")
    }

    /// Close the item as cancelled, which stops its bindings.
    async fn cancel(service: &WorkGraphService, item: &WorkItem) -> WorkItem {
        let item = current(service, item).await;
        service
            .close(CloseWorkItemRequest {
                id: item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status: WorkStatus::Cancelled,
            })
            .await
            .expect("cancel")
    }

    /// The bindings in the order a run reads them, with their items.
    fn in_reading_order(
        mut bindings: Vec<(WorkItem, WorkAttentionBinding)>,
    ) -> Vec<(WorkItem, WorkAttentionBinding)> {
        bindings.sort_by(|left, right| left.1.binding_id.cmp(&right.1.binding_id));
        bindings
    }

    // --- the durable store ---

    /// A WorkGraph file in a temporary directory, written with no ledger: what
    /// a store that existed before the ledger holds. Its store object holds
    /// a continuity witness, as a host's store does before its start, unless
    /// the row asks for one that holds none. The witness is the ledger's own
    /// in-memory one, kept by the scene outside the file and across a
    /// reopen, as a host keeps its witness outside the state it reopens.
    struct Durable {
        dir: tempfile::TempDir,
        store: Arc<SqliteWorkGraphStore>,
        service: WorkGraphService,
        witness: Option<Arc<KeptWitness>>,
    }

    impl Durable {
        fn path(dir: &tempfile::TempDir) -> PathBuf {
            dir.path().join("workgraph.sqlite")
        }

        fn legacy() -> Self {
            Self::over(
                tempfile::tempdir().expect("temporary directory"),
                Some(Arc::new(KeptWitness::default())),
            )
        }

        /// A legacy store whose store object holds no continuity witness.
        fn legacy_without_a_witness() -> Self {
            Self::over(tempfile::tempdir().expect("temporary directory"), None)
        }

        fn over(dir: tempfile::TempDir, witness: Option<Arc<KeptWitness>>) -> Self {
            let store = Arc::new(SqliteWorkGraphStore::open(Self::path(&dir)).expect("open"));
            if let Some(witness) = &witness {
                store
                    .hold_attention_continuity_witness(witness.clone())
                    .expect("the store takes its witness");
            }
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            Self {
                dir,
                store,
                service,
                witness,
            }
        }

        /// A new store object over the same file, holding the same witness.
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

        /// Whether a continuity witness was enrolled for the file's ledger.
        fn enrolled(&self) -> bool {
            self.raw()
                .query_row(
                    "SELECT enrolled FROM workgraph_attention_weighing_head WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .expect("the ledger's head")
        }

        /// This store's service as a host builds it: the host's opt-in and
        /// the store it opened, put on the service.
        fn host(&self, opt_in: AttentionLedgerOptIn) -> WorkGraphService {
            WorkGraphService::with_scope(self.store.clone(), "realm", WorkNamespace::default())
                .with_attention_ledger_host(AttentionLedgerHost::of_sqlite_store(
                    self.store.clone(),
                    opt_in,
                ))
        }

        /// Every file of the store's directory with its bytes.
        fn directory_bytes(&self) -> std::collections::BTreeMap<String, Vec<u8>> {
            std::fs::read_dir(self.dir.path())
                .expect("the store's directory")
                .map(|entry| {
                    let path = entry.expect("a directory entry").path();
                    (
                        path.file_name()
                            .expect("a file name")
                            .to_string_lossy()
                            .into_owned(),
                        std::fs::read(&path).expect("a file's bytes"),
                    )
                })
                .collect()
        }

        /// A plain connection to the file, for what no store method does.
        fn raw(&self) -> rusqlite::Connection {
            rusqlite::Connection::open(Self::path(&self.dir)).expect("a plain connection")
        }

        /// Stamp the file's ledger with the version after the one this
        /// binary knows, and answer that version.
        fn give_the_ledger_a_later_version(&self) -> i64 {
            let later = super::super::ATTENTION_WEIGHING_DOMAIN.supported_version() + 1;
            let moved = self
                .raw()
                .execute(
                    "UPDATE meerkat_schema SET version = ?1
                      WHERE domain = 'workgraph-attention-weighing'",
                    rusqlite::params![later],
                )
                .expect("a later ledger version");
            assert_eq!(moved, 1);
            later
        }

        fn create_ledger(&self) {
            self.store
                .ensure_attention_weighing_ledger()
                .expect("the ledger");
        }

        fn adopt(&self) -> AttentionLedgerAdoption {
            self.store
                .adopt_attention_weighing_ledger()
                .expect("the run")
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

        fn mark(
            &self,
            binding: &WorkAttentionBinding,
        ) -> Result<AttentionWeighing, AttentionLedgerError> {
            self.store.mark_attention_unweighed_at(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                binding.machine_state.revision,
                super::super::AttentionWriteAttribution::NotStated,
                Utc::now(),
            )
        }

        fn decide(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
        ) -> AttentionTurnStartDecision {
            self.store
                .decide_attention_turn_start_at(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    offer(binding, item),
                    Utc::now(),
                )
                .expect("decision")
        }

        /// Every object of the file's catalog and every row of every table,
        /// one line each, sorted.
        fn whole_file(&self) -> Vec<String> {
            let conn = self.raw();
            let mut lines = Vec::new();
            let mut tables = Vec::new();
            {
                let mut statement = conn
                    .prepare("SELECT type, name, tbl_name, COALESCE(sql, '') FROM sqlite_master")
                    .expect("prepare");
                let mut rows = statement.query([]).expect("catalog");
                while let Some(row) = rows.next().expect("object") {
                    let kind: String = row.get(0).expect("type");
                    let name: String = row.get(1).expect("name");
                    let table: String = row.get(2).expect("table");
                    let sql: String = row.get(3).expect("sql");
                    if kind == "table" {
                        tables.push(name.clone());
                    }
                    lines.push(format!("catalog|{kind}|{name}|{table}|{sql}"));
                }
            }
            for table in tables {
                let mut statement = conn
                    .prepare(&format!("SELECT * FROM \"{table}\""))
                    .expect("prepare");
                let columns = statement.column_count();
                let mut rows = statement.query([]).expect("rows");
                while let Some(row) = rows.next().expect("row") {
                    let values = (0..columns)
                        .map(|column| row.get::<_, rusqlite::types::Value>(column).expect("value"))
                        .collect::<Vec<_>>();
                    lines.push(format!("row|{table}|{values:?}"));
                }
            }
            lines.sort();
            lines
        }

        /// The file as an opener that knows only the released domain reads
        /// it: every line but the ledger's own objects, rows and schema
        /// record.
        fn released_view(&self) -> Vec<String> {
            self.whole_file()
                .into_iter()
                .filter(|line| !Self::is_ledger_line(line))
                .collect()
        }

        /// The ledger's lines: its two tables' rows (the head among them),
        /// its objects and its schema record.
        fn ledger(&self) -> Vec<String> {
            self.whole_file()
                .into_iter()
                .filter(|line| Self::is_ledger_line(line))
                .collect()
        }

        /// The ledger's lines with the head given by its other columns:
        /// its record of the store's event sequence moves with every write
        /// of a store object that holds the witness, and is left out.
        fn ledger_but_for_the_store_record(&self) -> Vec<String> {
            let mut lines: Vec<String> = self
                .ledger()
                .into_iter()
                .filter(|line| !line.starts_with("row|workgraph_attention_weighing_head|"))
                .collect();
            let head: (i64, String, i64, i64, bool) = self
                .raw()
                .query_row(
                    "SELECT epoch, store_identity, committed_starts, committed_resolutions,
                            enrolled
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
                .expect("the ledger's head");
            lines.push(format!("head|{head:?}"));
            lines
        }

        fn is_ledger_line(line: &str) -> bool {
            line.contains("workgraph_attention_weighing")
                || line.contains("workgraph-attention-weighing")
        }

        /// The ledger rows the file holds.
        fn ledger_rows(&self) -> usize {
            self.ledger()
                .iter()
                .filter(|line| line.starts_with("row|workgraph_attention_weighing|"))
                .count()
        }

        fn head_epoch(&self) -> i64 {
            self.raw()
                .query_row(
                    "SELECT epoch FROM workgraph_attention_weighing_head WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .expect("the ledger's head")
        }

        /// Remove a binding's own row, as a prune does, by its id.
        fn remove_binding(&self, binding: &WorkAttentionBinding) {
            let removed = self
                .raw()
                .execute(
                    "DELETE FROM workgraph_attention WHERE binding_id = ?1",
                    rusqlite::params![binding.binding_id.as_str()],
                )
                .expect("remove the binding");
            assert_eq!(removed, 1);
        }

        /// Remove a binding's ledger row: what a binding made by a binary
        /// that does not know the ledger looks like.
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

        /// Make the file refuse the insert of this binding's ledger row,
        /// and stop refusing it.
        fn refuse_the_row_of(&self, binding: &WorkAttentionBinding, refuse: bool) {
            let statement = if refuse {
                format!(
                    "CREATE TRIGGER refuse_one_row
                     BEFORE INSERT ON workgraph_attention_weighing
                     WHEN NEW.binding_id = '{}'
                     BEGIN SELECT RAISE(ABORT, 'this row is refused'); END;",
                    binding.binding_id
                )
            } else {
                "DROP TRIGGER refuse_one_row;".to_string()
            };
            self.raw().execute_batch(&statement).expect("the trigger");
        }

        /// Rewrite a stored binding so that it no longer decodes: still
        /// JSON that names its item, or not JSON at all.
        fn damage_binding(&self, binding: &WorkAttentionBinding, beyond_json: bool) {
            let conn = self.raw();
            let damaged = if beyond_json {
                "not json".to_string()
            } else {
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
                value.to_string()
            };
            let changed = conn
                .execute(
                    "UPDATE workgraph_attention SET attention_json = ?1 WHERE binding_id = ?2",
                    rusqlite::params![damaged, binding.binding_id.as_str()],
                )
                .expect("damage the binding");
            assert_eq!(changed, 1);
        }

        /// Store the binding under a key its own stored form does not name.
        fn misfile_binding(&self, binding: &WorkAttentionBinding) {
            let changed = self
                .raw()
                .execute(
                    "UPDATE workgraph_attention SET binding_id = binding_id || '-misfiled'
                      WHERE binding_id = ?1",
                    rusqlite::params![binding.binding_id.as_str()],
                )
                .expect("misfile the binding");
            assert_eq!(changed, 1);
        }

        /// Take the item out of the store's reach, and put it back.
        fn hide_item(&self, item: &WorkItem, hidden: bool) {
            let (from, to) = if hidden {
                (item.id.to_string(), format!("{}-hidden", item.id))
            } else {
                (format!("{}-hidden", item.id), item.id.to_string())
            };
            let changed = self
                .raw()
                .execute(
                    "UPDATE workgraph_items SET item_id = ?2 WHERE item_id = ?1",
                    rusqlite::params![from, to],
                )
                .expect("move the item's row");
            assert_eq!(changed, 1);
        }

        /// With the host's switch on, no binding of the store can start a
        /// turn: each of the `expected` bindings answers unresolved or that
        /// it is not Active, and no decision writes a row.
        async fn assert_nothing_is_eligible(&self, expected: usize) {
            let bindings = self
                .service
                .list_attention(AttentionListRequest {
                    realm_id: None,
                    namespace: None,
                    target: None,
                    status: None,
                })
                .await
                .expect("list")
                .attention;
            assert_eq!(bindings.len(), expected, "every binding is asked");
            let before = self.ledger();
            for binding in &bindings {
                let item = self
                    .service
                    .get(None, None, binding.work_ref.item_id.clone())
                    .await
                    .expect("item");
                let decision = self.decide(binding, &item);
                assert!(
                    matches!(
                        decision,
                        AttentionTurnStartDecision::Unresolved
                            | AttentionTurnStartDecision::NotActive
                    ),
                    "binding {} answered {decision:?}",
                    binding.binding_id
                );
            }
            assert_eq!(self.ledger(), before, "no decision wrote a row");
        }

        /// The record is unresolved and closed: no mark, no start, and
        /// nothing written.
        fn assert_closed_unresolved(&self, binding: &WorkAttentionBinding, item: &WorkItem) {
            let before = self.row(binding);
            assert_eq!(
                before.as_ref().map(|row| row.weighing),
                Some(unresolved()),
                "the record is unresolved"
            );
            assert!(
                machine_refused(&self.mark(binding)),
                "an unresolved record takes no mark"
            );
            assert_eq!(
                self.decide(binding, item),
                AttentionTurnStartDecision::Unresolved
            );
            assert_eq!(self.row(binding), before, "nothing was written");
        }
    }

    /// EVERY LEGACY BINDING ENDS UNRESOLVED. A store written with no ledger
    /// gets the ledger, and each of its bindings gets the machine's first
    /// record as unresolved, whatever its item did since: none is baselined.
    #[tokio::test]
    async fn adoption_gives_every_legacy_binding_an_unresolved_first_record() {
        let scene = Durable::legacy();
        let (item, first) = goal(&scene.service, "older than the ledger").await;
        let second = bind(&scene.service, &item).await;
        let (moved_item, moved) = goal(&scene.service, "its item moved since").await;
        let moved_item = move_item(&scene.service, &moved_item).await;
        let (claimed_item, claimed) = goal(&scene.service, "claimed by its target").await;
        let claimed_item = claim_for(&scene.service, &claimed_item, &claimed).await;
        assert!(scene.ledger().is_empty(), "the file has no ledger yet");
        // A store no run was made on: every weighing call names the
        // missing ledger.
        assert!(matches!(
            scene.mark(&first),
            Err(AttentionLedgerError::NoLedger)
        ));
        assert!(matches!(
            scene.store.decide_attention_turn_start_at(
                &first.work_ref.realm_id,
                &first.work_ref.namespace,
                &first.binding_id,
                offer(&first, &item),
                Utc::now(),
            ),
            Err(AttentionLedgerError::NoLedger)
        ));

        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 4,
                unrecordable: 0,
            }
        );
        assert_eq!(scene.ledger_rows(), 4);
        assert_eq!(scene.head_epoch(), 1);
        for (binding, item) in [
            (&first, &item),
            (&second, &item),
            (&moved, &moved_item),
            (&claimed, &claimed_item),
        ] {
            let row = scene.row(binding).expect("the binding has its row");
            assert_eq!(row.weighing, unresolved());
            assert_eq!(row.row_revision, 1);
            assert_eq!(row.epoch, 1);
            assert_eq!(row.item_id, item.id.as_str());
            assert_eq!(row.target_key, binding.target.target_key());
        }
    }

    /// NO REPLAY. A binding the run recorded takes no start and no mark,
    /// whatever its item does and under its target's own live claim, and it
    /// is read back so by a new store object. A binding created beside it
    /// begins unresolved too. A goal created after the run is recorded as
    /// any goal of a store with the ledger is.
    #[tokio::test]
    async fn adoption_starts_nothing_for_a_binding_it_recorded() {
        let scene = Durable::legacy();
        let (item, binding) = goal(&scene.service, "a turn would be owed").await;
        move_item(&scene.service, &item).await;
        let item = claim_for(&scene.service, &item, &binding).await;
        scene.adopt();
        scene.assert_closed_unresolved(&binding, &item);

        let item = move_item(&scene.service, &item).await;
        scene.assert_closed_unresolved(&binding, &item);
        let scene = scene.reopen();
        scene.assert_closed_unresolved(&binding, &item);

        let beside = bind(&scene.service, &item).await;
        scene.assert_closed_unresolved(&beside, &item);

        let (fresh_item, fresh) = goal(&scene.service, "created after the run").await;
        assert_eq!(
            scene.row(&fresh).expect("row").weighing,
            baselined_at(fresh_item.revision)
        );
        let fresh_item = move_item(&scene.service, &fresh_item).await;
        scene.mark(&fresh).expect("mark");
        assert_eq!(
            scene.decide(&fresh, &fresh_item),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
    }

    /// A RECORDED BINDING'S REPLACEMENT BEGINS UNRESOLVED. What a replacement
    /// begins as is decided from the record of the binding it replaces and
    /// from who made it; over a record that is unresolved it begins
    /// unresolved, whoever made it. A binding the run recorded is
    /// unresolved, and stays so though its item has moved since the run: its
    /// replacement begins unresolved, the replaced binding's row is as the
    /// run wrote it, and no binding of the store can start a turn.
    #[tokio::test]
    async fn adoption_record_gives_its_replacement_no_turn() {
        let scene = Durable::legacy();
        let (item, binding) = goal(&scene.service, "replaced after the run").await;
        scene.adopt();
        let item = move_item(&scene.service, &item).await;
        scene.assert_closed_unresolved(&binding, &item);
        let recorded = scene.row(&binding);

        let (replaced, replacement) = reassign(&scene.service, &binding).await;
        let item = current(&scene.service, &item).await;
        scene.assert_closed_unresolved(&replacement, &item);
        assert_eq!(
            scene.row(&replaced),
            recorded,
            "the replaced binding's row is as the run wrote it"
        );
        scene.assert_nothing_is_eligible(2).await;
    }

    /// A BINDING THAT HAS A ROW IS NOT TOUCHED. In a store that has the
    /// ledger, a baselined row, a row at "started" and a row that cannot be
    /// read stay exactly as stored; only the binding with no row gets one.
    #[tokio::test]
    async fn adoption_leaves_a_binding_that_has_a_row_untouched() {
        let scene = Durable::legacy();
        scene.create_ledger();
        let (_, baselined) = goal(&scene.service, "recorded at its creation").await;
        let (started_item, started) = goal(&scene.service, "a start outstanding").await;
        let started_item = move_item(&scene.service, &started_item).await;
        scene.mark(&started).expect("mark");
        assert_eq!(
            scene.decide(&started, &started_item),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        let (_, unreadable) = goal(&scene.service, "its row cannot be read").await;
        let changed = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = 'not a record'
                  WHERE binding_id = ?1",
                rusqlite::params![unreadable.binding_id.as_str()],
            )
            .expect("spoil the row");
        assert_eq!(changed, 1);
        let (_, without) = goal(&scene.service, "made without a row").await;
        scene.remove_row(&without);
        let before = scene.ledger();
        let baselined_row = scene.row(&baselined);
        let started_row = scene.row(&started);

        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 1,
                unrecordable: 0,
            }
        );
        let after = scene.ledger();
        assert!(
            before.iter().all(|line| after.contains(line)),
            "every line the ledger held is still there as it was"
        );
        assert_eq!(after.len(), before.len() + 1, "one row is new");
        assert_eq!(scene.row(&baselined), baselined_row);
        assert_eq!(scene.row(&started), started_row);
        assert_eq!(scene.row(&without).expect("row").weighing, unresolved());
    }

    /// A SECOND RUN IS A NO-OP. It writes no row, moves no row's revision or
    /// time, leaves the head and the schema record, and changes nothing else
    /// in the file.
    #[tokio::test]
    async fn adoption_run_again_writes_nothing() {
        let scene = Durable::legacy();
        let (item, _) = goal(&scene.service, "older than the ledger").await;
        bind(&scene.service, &item).await;
        let (_, paused) = goal(&scene.service, "paused before the ledger").await;
        pause(&scene.service, &paused).await;
        let first = scene.adopt();
        assert_eq!(first.adopted, 3);
        let before = scene.whole_file();

        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 0,
                unrecordable: 0,
            }
        );
        assert_eq!(scene.whole_file(), before);
        let scene = scene.reopen();
        scene.adopt();
        assert_eq!(scene.whole_file(), before);
    }

    /// A LEDGER OF ANOTHER EPOCH IS NOT PUT RIGHT. After a declared restore
    /// the head stays where the declaration put it and a row of the earlier
    /// epoch stays of that epoch, so it is still trusted by nothing. A
    /// binding with no row is recorded unresolved in the ledger's epoch.
    #[tokio::test]
    async fn adoption_does_not_mend_a_ledger_of_another_epoch() {
        let scene = Durable::legacy();
        scene.create_ledger();
        let (item, recorded) = goal(&scene.service, "recorded before the restore").await;
        let (without_item, without) = goal(&scene.service, "made without a row").await;
        scene.remove_row(&without);
        assert_eq!(
            scene
                .store
                .declare_attention_weighing_restored()
                .expect("the declaration"),
            2
        );
        let recorded_row = scene.row(&recorded).expect("row");
        assert_eq!(recorded_row.epoch, 1);

        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 1,
                unrecordable: 0,
            }
        );
        assert_eq!(scene.head_epoch(), 2);
        assert_eq!(scene.row(&recorded), Some(recorded_row));
        assert_eq!(
            scene.decide(&recorded, &item),
            AttentionTurnStartDecision::Untrusted
        );
        assert_eq!(scene.row(&without).expect("row").epoch, 2);
        scene.assert_closed_unresolved(&without, &without_item);

        // A run, a declared restore, a run: the second run writes nothing,
        // and the row the first run wrote stays of the epoch it was written
        // in, trusted by nothing.
        assert_eq!(
            scene
                .store
                .declare_attention_weighing_restored()
                .expect("the declaration"),
            3
        );
        let before = scene.whole_file();
        assert_eq!(scene.adopt(), AttentionLedgerAdoption::default());
        assert_eq!(scene.whole_file(), before);
        assert_eq!(scene.row(&without).expect("row").epoch, 2);
        assert_eq!(
            scene.decide(&without, &without_item),
            AttentionTurnStartDecision::Untrusted
        );
    }

    /// THE ROWS ARE ALL WRITTEN OR NONE IS. The writing step, called on its
    /// own over a durable store that has the ledger: the write of the last
    /// row it reaches fails, after the rows before it were written in the
    /// same transaction, and none of them is there. With the write let
    /// through every row is written.
    #[tokio::test]
    async fn adoption_writes_every_row_or_none() {
        let scene = Durable::legacy();
        let mut bindings = Vec::new();
        for title in ["the first", "the second", "the last"] {
            bindings.push(goal(&scene.service, title).await);
        }
        let bindings = in_reading_order(bindings);
        let (_, last) = bindings.last().expect("three bindings");
        scene.create_ledger();
        let before = scene.whole_file();
        scene.refuse_the_row_of(last, true);

        let refused = scene.store.adopt_attention_weighing_rows();
        assert!(
            matches!(
                &refused,
                Err(AttentionLedgerError::Store(inner))
                    if inner.to_string().contains("this row is refused")
            ),
            "the write of the last row failed, got {refused:?}"
        );
        assert_eq!(scene.ledger_rows(), 0, "no row of the failed step is there");

        scene.refuse_the_row_of(last, false);
        assert_eq!(scene.whole_file(), before, "the failed step wrote nothing");
        assert_eq!(
            scene
                .store
                .adopt_attention_weighing_rows()
                .expect("the step")
                .adopted,
            3
        );
        assert_eq!(scene.ledger_rows(), 3);
    }

    /// A BINDING THAT CANNOT BE RECORDED STOPS NO OTHER. A stored binding
    /// that does not decode (still JSON, and not JSON at all), one stored
    /// under a key it does not name and one whose item the store does not
    /// hold stay without a row, and the bindings beside them are recorded in
    /// the same run. A second run only reads: it takes no write lock and
    /// writes nothing. With the item back, the next run records its binding.
    #[tokio::test]
    async fn adoption_leaves_a_binding_it_cannot_record_without_a_row() {
        let scene = Durable::legacy();
        let (item, sound) = goal(&scene.service, "sound").await;
        let (_, undecodable) = goal(&scene.service, "does not decode").await;
        let (_, not_json) = goal(&scene.service, "not json").await;
        let (lost_item, lost) = goal(&scene.service, "its item is gone").await;
        let (_, misfiled) = goal(&scene.service, "stored under another key").await;
        let (other_item, other) = goal(&scene.service, "sound too").await;
        scene.damage_binding(&undecodable, false);
        scene.damage_binding(&not_json, true);
        scene.misfile_binding(&misfiled);
        scene.hide_item(&lost_item, true);

        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 2,
                unrecordable: 4,
            }
        );
        assert_eq!(scene.ledger_rows(), 2);
        scene.assert_closed_unresolved(&sound, &item);
        scene.assert_closed_unresolved(&other, &other_item);
        // The next run finds only bindings it cannot record: it answers
        // while another connection holds the file's write lock, names the
        // four again and changes no line.
        let before = scene.whole_file();
        let holder = scene.raw();
        holder
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the file's write lock");
        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 0,
                unrecordable: 4,
            }
        );
        holder.execute_batch("ROLLBACK").expect("release the lock");
        assert_eq!(scene.whole_file(), before);

        scene.hide_item(&lost_item, false);
        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 1,
                unrecordable: 3,
            }
        );
        scene.assert_closed_unresolved(&lost, &lost_item);
        assert_eq!(scene.ledger_rows(), 3);
    }

    /// A STORE WITH NOTHING TO RECORD IS ONLY READ. With the ledger there
    /// and every binding recorded, a run takes no write lock: it answers
    /// while another connection holds the file's write lock, and no line of
    /// the file changes.
    #[tokio::test]
    async fn adoption_of_a_store_with_nothing_to_record_takes_no_write_lock() {
        let scene = Durable::legacy();
        goal(&scene.service, "older than the ledger").await;
        assert_eq!(scene.adopt().adopted, 1);
        let before = scene.whole_file();

        let holder = scene.raw();
        holder
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the file's write lock");
        assert_eq!(scene.adopt(), AttentionLedgerAdoption::default());
        holder.execute_batch("ROLLBACK").expect("release the lock");
        assert_eq!(scene.whole_file(), before);
    }

    /// A RUN CUT BETWEEN THE LEDGER AND ITS ROWS. In the durable store the
    /// ledger's creation and the rows are two transactions, so a run can end
    /// with the ledger there and none of its rows. The row makes that state
    /// with the run's own two steps: the creation call, then the writing
    /// step failing on its last write. Every binding then reads closed: a
    /// legacy binding has no record, so a decision answers that and a mark
    /// is refused, and nothing is written; a second binding of a legacy
    /// binding's item and the replacement of a legacy binding begin
    /// unresolved; a goal on a new item begins baselined. The next run
    /// records the legacy bindings unresolved, the replaced one among them,
    /// and leaves the rows written meanwhile as they are.
    #[tokio::test]
    async fn adoption_cut_after_the_ledger_leaves_every_binding_closed() {
        let scene = Durable::legacy();
        let mut bindings = Vec::new();
        for title in ["the first", "the second", "the last"] {
            bindings.push(goal(&scene.service, title).await);
        }
        let bindings = in_reading_order(bindings);
        let (_, last) = bindings.last().expect("three bindings");
        scene.create_ledger();
        scene.refuse_the_row_of(last, true);
        assert!(scene.store.adopt_attention_weighing_rows().is_err());
        scene.refuse_the_row_of(last, false);
        assert_eq!(scene.ledger_rows(), 0, "the ledger is there, with no row");

        // No record: nothing is decided, marked or written for a legacy
        // binding, though its item has moved.
        for (item, binding) in &bindings {
            let item = move_item(&scene.service, item).await;
            assert_eq!(
                scene.decide(binding, &item),
                AttentionTurnStartDecision::NoRecord
            );
            assert!(machine_refused(&scene.mark(binding)));
            assert_eq!(scene.row(binding), None, "nothing wrote a row");
        }

        // A second binding of a legacy binding's item, and the replacement
        // of a legacy binding, begin unresolved.
        let (first_item, first) = &bindings[0];
        let (second_item, second) = &bindings[1];
        let (last_item, last) = &bindings[2];
        let beside = bind(&scene.service, first_item).await;
        let first_item = current(&scene.service, first_item).await;
        scene.assert_closed_unresolved(&beside, &first_item);
        let (replaced, replacement) = reassign(&scene.service, second).await;
        let second_item = current(&scene.service, second_item).await;
        scene.assert_closed_unresolved(&replacement, &second_item);
        assert_eq!(scene.row(&replaced), None);

        // A goal on a new item begins baselined.
        let (fresh_item, fresh) = goal(&scene.service, "created after the ledger").await;
        assert_eq!(
            scene.row(&fresh).expect("row").weighing,
            baselined_at(fresh_item.revision)
        );
        let written_meanwhile = [
            scene.row(&beside),
            scene.row(&replacement),
            scene.row(&fresh),
        ];

        // The next run: the three legacy bindings are recorded unresolved,
        // the replaced one too, and the rows written meanwhile are as they
        // were.
        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 3,
                unrecordable: 0,
            }
        );
        scene.assert_closed_unresolved(first, &first_item);
        let last_item = current(&scene.service, last_item).await;
        scene.assert_closed_unresolved(last, &last_item);
        assert_eq!(scene.row(&replaced).expect("row").weighing, unresolved());
        assert_eq!(
            [
                scene.row(&beside),
                scene.row(&replacement),
                scene.row(&fresh),
            ],
            written_meanwhile
        );
    }

    /// A SUPERSEDED LEGACY BINDING AND THE PRUNE. The run records the
    /// superseded binding unresolved, and the released prune then leaves it:
    /// it takes no terminal binding whose record is unsettled. The binding
    /// and its row are still there, and a binding created on the item
    /// afterwards begins unresolved.
    #[tokio::test]
    async fn adoption_records_a_superseded_binding_and_the_prune_leaves_it() {
        let scene = Durable::legacy();
        let (item, original) = goal(&scene.service, "replaced before the ledger").await;
        let (replaced, replacement) = reassign(&scene.service, &original).await;
        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 2,
                unrecordable: 0,
            }
        );
        let replaced_row = scene.row(&replaced);
        assert_eq!(
            replaced_row.as_ref().map(|row| row.weighing),
            Some(unresolved())
        );

        let pruned = scene
            .service
            .prune_terminal_attention(AttentionPruneRequest {
                realm_id: None,
                namespace: None,
                updated_before: None,
            })
            .await
            .expect("prune")
            .pruned;
        assert_eq!(pruned, 0, "the prune leaves a binding recorded unresolved");
        scene
            .service
            .attention_binding(AttentionBindingRequest {
                binding_id: replaced.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the superseded binding is still there");
        assert_eq!(scene.row(&replaced), replaced_row, "and so is its row");

        let item = current(&scene.service, &item).await;
        scene.assert_closed_unresolved(&replacement, &item);
        let beside = bind(&scene.service, &item).await;
        let item = current(&scene.service, &item).await;
        scene.assert_closed_unresolved(&beside, &item);
    }

    /// AN ITEM OLDER THAN THE LEDGER WITH NO BINDING LEFT. A run has nothing
    /// to record for it, and it is closed all the same: the ledger's
    /// creation recorded it, so a binding made on it after the host's start
    /// begins unresolved, whether the item never had a binding or lost its
    /// binding before the start. An item made after the start begins
    /// baselined. The same holds when a start was cut after the ledger's
    /// creation.
    #[tokio::test]
    async fn host_start_leaves_an_older_item_without_bindings_closed() {
        let scene = Durable::legacy();
        let never_bound = plain_item(&scene.service, "older, never bound").await;
        let (lost_item, lost) = goal(&scene.service, "older, its binding removed").await;
        scene.remove_binding(&lost);
        let (kept_item, kept) = goal(&scene.service, "older, bound").await;

        scene
            .host(AttentionLedgerOptIn::OptedIn)
            .run_attention_ledger_host_start()
            .await
            .expect("the host start");
        assert_eq!(scene.ledger_rows(), 1, "one binding was there to record");
        scene.assert_closed_unresolved(&kept, &kept_item);

        let on_never_bound = bind(&scene.service, &never_bound).await;
        let never_bound = current(&scene.service, &never_bound).await;
        scene.assert_closed_unresolved(&on_never_bound, &never_bound);
        let on_lost = bind(&scene.service, &lost_item).await;
        let lost_item = current(&scene.service, &lost_item).await;
        scene.assert_closed_unresolved(&on_lost, &lost_item);

        let (new_item, new_goal) = goal(&scene.service, "made after the start").await;
        assert_eq!(
            scene.row(&new_goal).expect("row").weighing,
            baselined_at(new_item.revision)
        );
        let new_plain = plain_item(&scene.service, "made after the start, bound later").await;
        let on_new_plain = bind(&scene.service, &new_plain).await;
        assert_eq!(
            scene.row(&on_new_plain).expect("row").weighing,
            baselined_at(current(&scene.service, &new_plain).await.revision)
        );

        // A start cut after the ledger's creation: no row of a run, and the
        // older item is closed already.
        let scene = Durable::legacy();
        let never_bound = plain_item(&scene.service, "older, never bound").await;
        scene.create_ledger();
        assert_eq!(scene.ledger_rows(), 0);
        let on_never_bound = bind(&scene.service, &never_bound).await;
        let never_bound = current(&scene.service, &never_bound).await;
        scene.assert_closed_unresolved(&on_never_bound, &never_bound);
    }

    /// A BINDING IN EVERY PHASE IS RECORDED, AND NONE IS MADE ELIGIBLE. A
    /// paused, a superseded and a stopped binding get the same unresolved
    /// first record as an Active one. After the run no binding of the store
    /// can start a turn with the host's switch on: an Active one answers
    /// unresolved, the others that they are not Active, and a paused
    /// binding that is resumed answers unresolved. A second run has nothing
    /// to do.
    #[tokio::test]
    async fn adoption_records_a_binding_in_every_phase_and_makes_none_eligible() {
        let scene = Durable::legacy();
        let (item, active) = goal(&scene.service, "active").await;
        let (paused_item, paused) = goal(&scene.service, "paused before the ledger").await;
        let paused = pause(&scene.service, &paused).await;
        let (replaced_item, replaced) = goal(&scene.service, "replaced before the ledger").await;
        let (replaced, replacement) = reassign(&scene.service, &replaced).await;
        let (stopped_item, stopped) = goal(&scene.service, "stopped before the ledger").await;
        let stopped_item = cancel(&scene.service, &stopped_item).await;
        let stopped = scene
            .service
            .attention_binding(AttentionBindingRequest {
                binding_id: stopped.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the stopped binding")
            .attention;
        assert!(matches!(stopped.status, WorkAttentionStatus::Stopped));

        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 5,
                unrecordable: 0,
            }
        );
        for binding in [&active, &paused, &replaced, &replacement, &stopped] {
            let row = scene.row(binding).expect("the binding has its row");
            assert_eq!(row.weighing, unresolved());
            assert_eq!(row.row_revision, 1);
        }
        scene.assert_closed_unresolved(&active, &item);
        scene.assert_closed_unresolved(&replacement, &replaced_item);
        for (binding, item) in [
            (&paused, &paused_item),
            (&replaced, &replaced_item),
            (&stopped, &stopped_item),
        ] {
            assert_eq!(
                scene.decide(binding, item),
                AttentionTurnStartDecision::NotActive
            );
            assert!(machine_refused(&scene.mark(binding)));
        }
        scene.assert_nothing_is_eligible(5).await;

        let resumed = resume(&scene.service, &paused).await;
        scene.assert_closed_unresolved(&resumed, &paused_item);
        scene.assert_nothing_is_eligible(5).await;
        let before = scene.whole_file();
        assert_eq!(scene.adopt(), AttentionLedgerAdoption::default());
        assert_eq!(scene.whole_file(), before);
    }

    /// THE OLDER OPENER. An opener that does not know the ledger names only
    /// the released WorkGraph domain. After a run: every catalog object and
    /// every row it reads is what it was before the run; the released
    /// domain's own open protocol accepts the file and migrates nothing; a
    /// new store object opens it and does everything the ledger's change
    /// left as it was (reads, an item write, a claim and its release, a
    /// pause and a resume, the rebuild from events) without a ledger row
    /// moving, the head's record of the store's event sequence apart (the
    /// scene's store object holds the witness, and its writes keep that
    /// record level); and a binding made the way such an opener makes one, with no
    /// row, starts nothing. No released binary is run here: the opener is
    /// the released domain's protocol and the store's unchanged operations.
    #[tokio::test]
    async fn adopted_store_opens_and_works_for_an_opener_that_does_not_know_the_ledger() {
        let scene = Durable::legacy();
        let (item, binding) = goal(&scene.service, "older than the ledger").await;
        let (_, replaced) = goal(&scene.service, "replaced before the ledger").await;
        reassign(&scene.service, &replaced).await;
        let before = scene.released_view();
        assert_eq!(
            before,
            scene.whole_file(),
            "the file holds nothing else yet"
        );

        scene.adopt();
        assert_eq!(
            scene.released_view(),
            before,
            "the run changed nothing the released domain holds"
        );
        assert_eq!(
            scene.whole_file().len(),
            before.len() + scene.ledger().len(),
            "what the run added is the ledger's alone"
        );

        // The released domain's open, naming that domain only.
        {
            let mut conn = meerkat_sqlite::open_with(
                &Durable::path(&scene.dir),
                meerkat_sqlite::ConnectionProfile::PRIMARY,
                meerkat_sqlite::OpenOptions {
                    schema_preflight: &[&crate::WORKGRAPH_DOMAIN],
                    ..Default::default()
                },
            )
            .expect("the released domain's open");
            let report =
                meerkat_sqlite::apply_domain_migrations(&mut conn, &crate::WORKGRAPH_DOMAIN)
                    .expect("the released domain's migrations");
            assert!(!report.migrated());
            assert_eq!(
                report.to_version,
                crate::WORKGRAPH_DOMAIN.supported_version()
            );
            meerkat_sqlite::preflight_schema_eligibility(&conn, &crate::WORKGRAPH_DOMAIN)
                .expect("the released domain is eligible");
        }
        assert_eq!(scene.released_view(), before);

        // A new store object, and what the ledger's change left as it was.
        let scene = scene.reopen();
        let ledger = scene.ledger_but_for_the_store_record();
        assert_eq!(current(&scene.service, &item).await.id, item.id);
        let listed = scene
            .service
            .list_attention(AttentionListRequest {
                realm_id: None,
                namespace: None,
                target: None,
                status: None,
            })
            .await
            .expect("list")
            .attention;
        assert_eq!(listed.len(), 3);
        let read = scene
            .service
            .attention_binding(AttentionBindingRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("binding")
            .attention;
        assert_eq!(read, binding);
        move_item(&scene.service, &item).await;
        claim_for(&scene.service, &item, &binding).await;
        release(&scene.service, &item).await;
        let paused = pause(&scene.service, &binding).await;
        let resumed = resume(&scene.service, &paused).await;
        scene
            .store
            .rebuild_projection_from_events()
            .expect("rebuild");
        let item = current(&scene.service, &item).await;
        assert_eq!(
            scene.ledger_but_for_the_store_record(),
            ledger,
            "none of it moved a ledger row, the head's store record apart"
        );
        scene.assert_closed_unresolved(&resumed, &item);

        // A binding as such an opener makes one: the binding, and no row.
        let (made_item, made) = goal(&scene.service, "made by the older opener").await;
        scene.remove_row(&made);
        assert_eq!(scene.ledger_but_for_the_store_record(), ledger);
        assert_eq!(
            scene.decide(&made, &made_item),
            AttentionTurnStartDecision::NoRecord
        );
        assert!(machine_refused(&scene.mark(&made)));
        assert_eq!(
            scene.ledger_but_for_the_store_record(),
            ledger,
            "nothing wrote a row"
        );
    }

    /// A LEDGER THIS BINARY CANNOT READ. A ledger of a version it does not
    /// know ends the run with that answer, and a ledger whose head cannot be
    /// read ends it too; in both the file is as it was, and the binding with
    /// no row still has none.
    #[tokio::test]
    async fn adoption_writes_nothing_into_a_ledger_it_cannot_read() {
        let scene = Durable::legacy();
        scene.create_ledger();
        let (_, without) = goal(&scene.service, "made without a row").await;
        scene.remove_row(&without);
        let later = scene.give_the_ledger_a_later_version();
        let before = scene.whole_file();
        assert!(matches!(
            scene.store.adopt_attention_weighing_ledger(),
            Err(AttentionLedgerError::UnknownLedgerVersion { version }) if version == later
        ));
        assert_eq!(scene.whole_file(), before, "the refused run wrote nothing");

        let scene = Durable::legacy();
        scene.create_ledger();
        let (_, without) = goal(&scene.service, "made without a row").await;
        scene.remove_row(&without);
        let spoiled = scene
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing_head SET epoch = -1",
                [],
            )
            .expect("spoil the head");
        assert_eq!(spoiled, 1);
        let before = scene.whole_file();
        let refused = scene.store.adopt_attention_weighing_ledger();
        assert!(
            matches!(
                &refused,
                Err(AttentionLedgerError::Store(inner))
                    if inner.to_string().contains("head cannot be read")
            ),
            "a head that cannot be read ends the run, got {refused:?}"
        );
        assert_eq!(scene.whole_file(), before, "the refused run wrote nothing");
    }

    /// A LEDGER OF AN EARLIER VERSION. Over a copy of a real store file
    /// whose ledger is of version 1, written by the build that had that
    /// version, with the row of one of its bindings taken out. Before a run
    /// this binary neither reads nor writes that ledger and says that it is
    /// of an earlier version; the run's writing step alone says the same
    /// and changes no line. A run does not stop at its reading step: its
    /// creation call migrates the ledger to this binary's version, and the
    /// run then records the binding without a row unresolved and leaves the
    /// rows the earlier build wrote. A second run has nothing to do. Over a
    /// second copy the same is read through the start of a host that opted
    /// in: the start is taken, the ledger is at this binary's version after
    /// it and the binding without a row is recorded unresolved, whichever
    /// step of the start migrated the ledger.
    #[tokio::test]
    async fn adoption_over_a_ledger_of_an_earlier_version_migrates_it_and_records() {
        const LEDGER_FILE_OF_VERSION_1: &[u8] =
            include_bytes!("../../../tests/data/attention_weighing_ledger_v1/workgraph.sqlite");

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
        let scene = Durable::over(dir, Some(Arc::new(KeptWitness::default())));
        assert_eq!(ledger_version(&scene), 1);
        let current = super::super::ATTENTION_WEIGHING_DOMAIN.supported_version();
        assert!(current > 1, "this binary knows a later ledger version");

        // One binding of the file loses its row, as a run that was cut
        // before its rows would have left it.
        let raw = scene.raw();
        let (binding_id, attention_json): (String, String) = raw
            .query_row(
                "SELECT a.binding_id, a.attention_json
                   FROM workgraph_attention a
                   JOIN workgraph_attention_weighing w
                     ON w.realm_id = a.realm_id
                    AND w.namespace = a.namespace
                    AND w.binding_id = a.binding_id
                  ORDER BY a.binding_id
                  LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("a binding of the file that has a row");
        let rows_of_the_earlier_build: i64 = raw
            .query_row(
                "SELECT COUNT(*) FROM workgraph_attention_weighing",
                [],
                |row| row.get(0),
            )
            .expect("the rows");
        let taken = raw
            .execute(
                "DELETE FROM workgraph_attention_weighing WHERE binding_id = ?1",
                rusqlite::params![binding_id],
            )
            .expect("take the row out");
        assert_eq!(taken, 1);
        drop(raw);
        let binding: WorkAttentionBinding =
            serde_json::from_str(&attention_json).expect("the stored binding");

        // Before a run: neither read nor written.
        let before = scene.whole_file();
        assert!(matches!(
            scene.mark(&binding),
            Err(AttentionLedgerError::EarlierLedgerVersion { version: 1 })
        ));
        assert!(matches!(
            scene.store.adopt_attention_weighing_rows(),
            Err(AttentionLedgerError::EarlierLedgerVersion { version: 1 })
        ));
        assert_eq!(scene.whole_file(), before);
        assert_eq!(ledger_version(&scene), 1);

        // A run: the creation call migrates, then the rows are written.
        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 1,
                unrecordable: 0,
            }
        );
        assert_eq!(ledger_version(&scene), current);
        assert_eq!(
            scene.row(&binding).expect("the run's row").weighing,
            unresolved()
        );
        let rows: i64 = scene
            .raw()
            .query_row(
                "SELECT COUNT(*) FROM workgraph_attention_weighing",
                [],
                |row| row.get(0),
            )
            .expect("the rows");
        assert_eq!(
            rows, rows_of_the_earlier_build,
            "the earlier build's other rows are there, and the run's one"
        );

        let after = scene.whole_file();
        assert_eq!(scene.adopt(), AttentionLedgerAdoption::default());
        assert_eq!(scene.whole_file(), after, "a second run writes nothing");

        // The same through a host's start, over a second copy of the file.
        let dir = tempfile::tempdir().expect("temporary directory");
        std::fs::write(Durable::path(&dir), LEDGER_FILE_OF_VERSION_1).expect("the copy");
        let scene = Durable::over(dir, Some(Arc::new(KeptWitness::default())));
        let taken = scene
            .raw()
            .execute(
                "DELETE FROM workgraph_attention_weighing WHERE binding_id = ?1",
                rusqlite::params![binding_id],
            )
            .expect("take the row out");
        assert_eq!(taken, 1);
        assert_eq!(ledger_version(&scene), 1);
        let start = scene
            .host(AttentionLedgerOptIn::OptedIn)
            .run_attention_ledger_host_start()
            .await;
        assert!(
            start.is_ok(),
            "the start of an opted-in host over a ledger of version 1: {start:?}"
        );
        assert_eq!(ledger_version(&scene), current);
        assert_eq!(
            scene.row(&binding).expect("the start's row").weighing,
            unresolved(),
            "the run was not ended by the earlier version"
        );
    }

    /// A LEDGER THAT LOST ITS HEAD. A file with the ledger's tables and no
    /// head row has no ledger. A run creates it again, and the creation
    /// makes it closed, at an epoch above every row the file already held,
    /// with no witness enrolled. The row that was there is left as stored,
    /// in its epoch, which nothing trusts now; the binding without one is
    /// recorded unresolved in the new epoch; nothing starts.
    #[tokio::test]
    async fn adoption_over_a_ledger_that_lost_its_head_leaves_it_closed() {
        let scene = Durable::legacy();
        scene.create_ledger();
        assert!(scene.enrolled(), "the first creation enrolled the witness");
        let (kept_item, kept) = goal(&scene.service, "recorded before the head was lost").await;
        let (without_item, without) = goal(&scene.service, "made without a row").await;
        scene.remove_row(&without);
        let kept_row = scene.row(&kept).expect("row");
        assert_eq!(kept_row.epoch, 1);
        let lost = scene
            .raw()
            .execute("DELETE FROM workgraph_attention_weighing_head", [])
            .expect("lose the head");
        assert_eq!(lost, 1);
        assert!(matches!(
            scene.mark(&kept),
            Err(AttentionLedgerError::NoLedger)
        ));

        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 1,
                unrecordable: 0,
            }
        );
        assert!(scene.head_epoch() > 1, "the new head is above every row");
        assert!(!scene.enrolled(), "the ledger was created closed");
        assert_eq!(scene.row(&kept), Some(kept_row));
        let recorded = scene.row(&without).expect("row");
        assert_eq!(recorded.weighing, unresolved());
        assert_eq!(i64::try_from(recorded.epoch).ok(), Some(scene.head_epoch()));
        // The store's witness is seated on the ledger that was lost, not on
        // the one the run created: continuity is not carried, whatever the
        // records say.
        for (binding, item) in [(&kept, &kept_item), (&without, &without_item)] {
            assert_eq!(
                scene.decide(binding, item),
                AttentionTurnStartDecision::ContinuityNotCarried
            );
        }
    }

    /// A STORE THAT HOLDS NO WITNESS. A run on it makes the ledger closed:
    /// no witness is enrolled for it. Every binding is recorded unresolved
    /// all the same, a goal made afterwards gets its first record, and
    /// every decision answers that continuity is not carried and writes
    /// nothing. So a host hands its store the witness before its start
    /// reaches the run. The row calls the run's own entries: whether a host
    /// start on such a store is taken at all is the seam's to say.
    #[tokio::test]
    async fn adoption_on_a_store_that_holds_no_witness_creates_a_closed_ledger() {
        let scene = Durable::legacy_without_a_witness();
        let (item, older) = goal(&scene.service, "older than the ledger").await;
        assert_eq!(
            scene.adopt(),
            AttentionLedgerAdoption {
                adopted: 1,
                unrecordable: 0,
            }
        );
        assert!(!scene.enrolled(), "no witness was enrolled");
        assert_eq!(scene.row(&older).expect("row").weighing, unresolved());

        let (made_item, made) = goal(&scene.service, "made after the run").await;
        assert_eq!(
            scene.row(&made).expect("row").weighing,
            baselined_at(made_item.revision)
        );
        let made_item = move_item(&scene.service, &made_item).await;
        scene.mark(&made).expect("what is owed is still recorded");
        let rows = scene.ledger();
        for (binding, item) in [(&older, &item), (&made, &made_item)] {
            assert_eq!(
                scene.decide(binding, item),
                AttentionTurnStartDecision::ContinuityNotCarried
            );
        }
        assert_eq!(scene.ledger(), rows, "no decision wrote a row");

        // The same file through a store that holds a witness: the ledger
        // exists, so nothing is enrolled, and it stays closed. The run's
        // host-start entry and a run itself change no line of the file.
        let scene = Durable::over(scene.dir, Some(Arc::new(KeptWitness::default())));
        let before = scene.whole_file();
        scene
            .store
            .adopt_attention_weighing_ledger_at_host_start(AttentionLedgerOptIn::OptedIn);
        assert_eq!(scene.adopt(), AttentionLedgerAdoption::default());
        assert_eq!(scene.whole_file(), before);
        assert!(!scene.enrolled());
    }

    /// A HOST THAT DID NOT OPT IN. Its start leaves the store byte for byte:
    /// every file of the store's directory holds the bytes it held, through
    /// the store's entry and through the service as a host runs it. The
    /// store still has no ledger and answers so.
    #[tokio::test]
    async fn host_start_of_a_host_that_did_not_opt_in_leaves_the_store_byte_for_byte() {
        let scene = Durable::legacy();
        let (_, binding) = goal(&scene.service, "older than the ledger").await;
        let (_, paused) = goal(&scene.service, "paused before the ledger").await;
        pause(&scene.service, &paused).await;
        let before = scene.directory_bytes();
        assert!(before.contains_key("workgraph.sqlite"));

        scene
            .store
            .adopt_attention_weighing_ledger_at_host_start(AttentionLedgerOptIn::OptedOut);
        assert_eq!(scene.directory_bytes(), before);

        scene
            .host(AttentionLedgerOptIn::OptedOut)
            .run_attention_ledger_host_start()
            .await
            .expect("the host start");
        assert_eq!(scene.directory_bytes(), before);

        // A service whose host stated nothing has no store to act on.
        scene
            .service
            .run_attention_ledger_host_start()
            .await
            .expect("the host start");
        assert_eq!(scene.directory_bytes(), before);

        assert!(scene.ledger().is_empty(), "the file has no ledger");
        assert!(matches!(
            scene.mark(&binding),
            Err(AttentionLedgerError::NoLedger)
        ));
    }

    /// A HOST THAT OPTED IN. Its first start gives the store the ledger and
    /// records every binding unresolved, whatever its phase, and no binding
    /// can start a turn. Every later start only reads: it answers while
    /// another connection holds the file's write lock and no line of the
    /// file changes, however often it runs. That is the rule for the whole
    /// start, the seam's enrol and settle steps with the run, when no start
    /// is pending and the store's witness can say so: over a ledger that is
    /// enrolled and that the witness carries, each step then answers from a
    /// read. Its limit: a start takes the write lock once, for the settling
    /// reading, when the witness does not carry the ledger (put back,
    /// unseated, or another ledger's witness), when it holds a pending
    /// start, or when it cannot say whether it holds one. A declared restore
    /// between two starts raises the epoch, and the next start rewrites no
    /// row into it.
    #[tokio::test]
    async fn host_start_of_an_opted_in_host_records_every_binding_and_then_only_reads() {
        let scene = Durable::legacy();
        let (item, active) = goal(&scene.service, "active").await;
        let (_, paused) = goal(&scene.service, "paused before the ledger").await;
        let paused = pause(&scene.service, &paused).await;
        let (_, replaced) = goal(&scene.service, "replaced before the ledger").await;
        let (replaced, replacement) = reassign(&scene.service, &replaced).await;
        let host = scene.host(AttentionLedgerOptIn::OptedIn);

        host.run_attention_ledger_host_start()
            .await
            .expect("the first host start");
        assert_eq!(scene.head_epoch(), 1);
        // The ledger is one schema domain of the file, under the name the
        // storage doctor's registry knows (`KNOWN_LEDGER_DOMAINS` in
        // meerkat-store's doctor). A second domain here would be an unknown
        // one to that doctor until it is listed there.
        let domains = scene
            .raw()
            .prepare("SELECT domain FROM meerkat_schema ORDER BY domain")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(0))
            .expect("the file's schema domains")
            .collect::<Result<Vec<_>, _>>()
            .expect("domains");
        assert_eq!(domains, ["workgraph", "workgraph-attention-weighing"]);
        assert_eq!(
            super::super::ATTENTION_WEIGHING_DOMAIN.name,
            "workgraph-attention-weighing"
        );
        for binding in [&active, &paused, &replaced, &replacement] {
            assert_eq!(
                scene
                    .row(binding)
                    .expect("the binding has its row")
                    .weighing,
                unresolved()
            );
        }
        scene.assert_closed_unresolved(&active, &item);
        scene.assert_nothing_is_eligible(4).await;

        let before = scene.whole_file();
        let holder = scene.raw();
        holder
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the file's write lock");
        for _ in 0..3 {
            host.run_attention_ledger_host_start()
                .await
                .expect("a later host start");
        }
        holder.execute_batch("ROLLBACK").expect("release the lock");
        assert_eq!(scene.whole_file(), before);

        assert_eq!(
            scene
                .store
                .declare_attention_weighing_restored()
                .expect("the declaration"),
            2
        );
        let before = scene.whole_file();
        host.run_attention_ledger_host_start()
            .await
            .expect("the host start after the declared restore");
        assert_eq!(scene.whole_file(), before);
        assert_eq!(scene.row(&active).expect("row").epoch, 1);
        assert_eq!(
            scene.decide(&active, &item),
            AttentionTurnStartDecision::Untrusted
        );
    }

    /// A HOST START WHOSE RUN CANNOT WRITE STILL ANSWERS; A LEDGER OF A LATER
    /// VERSION IS LEFT WHOLE. With the run's writing step failing, an
    /// opted-in host's start still answers, the ledger holds none of the
    /// run's rows and every binding reads "no record"; the next start
    /// records them all. A ledger of a version this binary does not know is
    /// another matter. By the host start's rule an opted-in start over it
    /// is refused: the seam enrols the ledger before the run, and that step
    /// names the version. The refusal is the seam's, and the seam's rows
    /// hold it. This row holds what stays true whatever the start answers:
    /// the run's own entry answers and a run names the version, no line of
    /// the file changes, and a host that turns the key off starts over the
    /// same file and leaves it whole.
    #[tokio::test]
    async fn host_start_that_cannot_record_is_not_a_failed_start() {
        let scene = Durable::legacy();
        let mut bindings = Vec::new();
        for title in ["the first", "the second", "the last"] {
            bindings.push(goal(&scene.service, title).await);
        }
        let bindings = in_reading_order(bindings);
        let (_, last) = bindings.last().expect("three bindings");
        let host = scene.host(AttentionLedgerOptIn::OptedIn);
        // The refusal can only be placed once the ledger's table is there,
        // as it is after a start that was cut before its rows.
        scene.create_ledger();
        scene.refuse_the_row_of(last, true);

        host.run_attention_ledger_host_start()
            .await
            .expect("the host start is not failed");
        assert_eq!(scene.ledger_rows(), 0, "none of the run's rows is there");
        for (item, binding) in &bindings {
            assert_eq!(
                scene.decide(binding, item),
                AttentionTurnStartDecision::NoRecord
            );
        }

        scene.refuse_the_row_of(last, false);
        host.run_attention_ledger_host_start()
            .await
            .expect("the next host start");
        assert_eq!(scene.ledger_rows(), 3);
        scene.assert_nothing_is_eligible(3).await;

        let scene = Durable::legacy();
        scene.create_ledger();
        let (_, without) = goal(&scene.service, "made without a row").await;
        scene.remove_row(&without);
        let later = scene.give_the_ledger_a_later_version();
        let before = scene.whole_file();
        // The run's own entries: the host-start entry answers, a run names
        // the version, and neither changes a line.
        scene
            .store
            .adopt_attention_weighing_ledger_at_host_start(AttentionLedgerOptIn::OptedIn);
        assert!(matches!(
            scene.store.adopt_attention_weighing_ledger(),
            Err(AttentionLedgerError::UnknownLedgerVersion { version }) if version == later
        ));
        assert_eq!(scene.whole_file(), before);
        // An opted-in host start as a whole: taken or refused by the seam's
        // rule, it changes no line.
        let opted_in_start = scene
            .host(AttentionLedgerOptIn::OptedIn)
            .run_attention_ledger_host_start()
            .await;
        assert_eq!(
            scene.whole_file(),
            before,
            "the opted-in start, which answered {opted_in_start:?}, left the file"
        );
        // The key turned off: the start is taken and the file is left.
        scene
            .host(AttentionLedgerOptIn::OptedOut)
            .run_attention_ledger_host_start()
            .await
            .expect("an opted-out host starts over a ledger of a later version");
        assert_eq!(scene.whole_file(), before);
        assert!(matches!(
            scene.mark(&without),
            Err(AttentionLedgerError::UnknownLedgerVersion { version }) if version == later
        ));
    }

    /// AN OPTED-OUT HOST OVER A STORE THAT HAS THE LEDGER. A host that opted
    /// in once and no longer does. Its start leaves every file of the store
    /// byte for byte. Its creating acts still write a first record, because
    /// they act on the ledger's presence and not on the host's opt-in, so
    /// the ledger stays whole across the opt-out; a mark still records what
    /// is owed. Nothing starts: a start asks the host's switch, and with it
    /// off a decision answers that the host opted out and writes nothing.
    /// When the host opts in again its start has nothing to record, the
    /// goal made meanwhile starts, and the older binding is still closed.
    #[tokio::test]
    async fn host_start_of_an_opted_out_host_over_a_ledger_keeps_it_whole_and_starts_nothing() {
        let scene = Durable::legacy();
        let (item, older) = goal(&scene.service, "older than the ledger").await;
        scene
            .host(AttentionLedgerOptIn::OptedIn)
            .run_attention_ledger_host_start()
            .await
            .expect("the opted-in host start");
        let before = scene.directory_bytes();

        scene
            .host(AttentionLedgerOptIn::OptedOut)
            .run_attention_ledger_host_start()
            .await
            .expect("the opted-out host start");
        assert_eq!(scene.directory_bytes(), before);

        let (made_item, made) = goal(&scene.service, "made while the host is opted out").await;
        assert_eq!(
            scene
                .row(&made)
                .expect("the creating act wrote a row")
                .weighing,
            baselined_at(made_item.revision)
        );
        let made_item = move_item(&scene.service, &made_item).await;
        scene.mark(&made).expect("what is owed is still recorded");
        let rows = scene.ledger();
        for (binding, item) in [(&older, &item), (&made, &made_item)] {
            let decision = scene
                .store
                .decide_attention_turn_start_at(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    AttentionTurnStartOffer {
                        turn_starts_enabled: false,
                        ..offer(binding, item)
                    },
                    Utc::now(),
                )
                .expect("decision");
            assert_eq!(decision, AttentionTurnStartDecision::OptedOut);
        }
        assert_eq!(scene.ledger(), rows, "no decision wrote a row");

        let before = scene.whole_file();
        scene
            .host(AttentionLedgerOptIn::OptedIn)
            .run_attention_ledger_host_start()
            .await
            .expect("the host start after opting in again");
        assert_eq!(scene.whole_file(), before);
        assert_eq!(
            scene.decide(&made, &made_item),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        scene.assert_closed_unresolved(&older, &item);
    }

    /// THE WAY OUT OF WHAT A START RECORDED. The records a host's start left
    /// unresolved are the ones an operator's read lists as behind the
    /// boundary: every binding the start recorded, a paused one among them,
    /// and not a goal made and started afterwards. An attributed
    /// reconciliation of one of them leaves it baselined at its item's
    /// revision, and once the item moves and is marked that binding starts.
    /// The others are still unresolved. A later start does not put a
    /// reconciled record back: it writes nothing.
    #[tokio::test]
    async fn host_start_records_are_what_a_reconciliation_behind_the_boundary_takes() {
        let scene = Durable::legacy();
        let (item, first) = goal(&scene.service, "older, reconciled later").await;
        let (other_item, other) = goal(&scene.service, "older, left unresolved").await;
        let (_, paused) = goal(&scene.service, "older, paused").await;
        let paused = pause(&scene.service, &paused).await;
        let host = scene.host(AttentionLedgerOptIn::OptedIn);
        host.run_attention_ledger_host_start()
            .await
            .expect("the host start");

        let (made_item, made) = goal(&scene.service, "made after the start").await;
        let made_item = move_item(&scene.service, &made_item).await;
        scene.mark(&made).expect("mark");
        assert_eq!(
            scene.decide(&made, &made_item),
            AttentionTurnStartDecision::Started { starts: 1 }
        );

        let behind = scene
            .store
            .attention_records_awaiting_reconciliation_at(
                &first.work_ref.realm_id,
                &first.work_ref.namespace,
                attention_dsl::AttentionReconciliationScope::RecordsBehindTheBoundary,
                Utc::now(),
            )
            .expect("the read");
        let mut listed = behind
            .iter()
            .map(|record| record.binding_id.to_string())
            .collect::<Vec<_>>();
        listed.sort();
        let mut recorded_by_the_start = [&first, &other, &paused]
            .map(|binding| binding.binding_id.to_string())
            .to_vec();
        recorded_by_the_start.sort();
        assert_eq!(listed, recorded_by_the_start);
        assert!(
            behind
                .iter()
                .all(|record| record.record == attention_dsl::AttentionWeighingRecord::Unresolved)
        );

        let reconciled = scene
            .store
            .reconcile_attention_weighing_at(
                &first.work_ref.realm_id,
                &first.work_ref.namespace,
                &first.binding_id,
                &AttentionReconciliation {
                    expected_binding_revision: first.machine_state.revision,
                    fenced_item_revision: item.revision,
                    offered_starts: 0,
                    grant: attention_dsl::AttentionReconciliationGrant::HostOperator,
                    scope: attention_dsl::AttentionReconciliationScope::RecordsBehindTheBoundary,
                    acknowledges_incomplete_end: false,
                    principal: "operator".to_string(),
                    reason: "the goal was read and no turn was running for it".to_string(),
                },
                Utc::now(),
            )
            .expect("the reconciliation");
        assert_eq!(reconciled, baselined_at(item.revision));

        let item = move_item(&scene.service, &item).await;
        scene.mark(&first).expect("mark");
        assert_eq!(
            scene.decide(&first, &item),
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        scene.assert_closed_unresolved(&other, &other_item);

        let before = scene.whole_file();
        host.run_attention_ledger_host_start()
            .await
            .expect("a later host start");
        assert_eq!(scene.whole_file(), before);
    }

    /// A GOAL RE-CREATED BEFORE THE HOST START. A host's start runs after
    /// whatever re-creates bindings of older ones in that start. A goal made
    /// anew from an older one before the ledger exists, with the original
    /// cancelled, is a binding without a record like any other: the start
    /// records the copy and the stopped original unresolved.
    #[tokio::test]
    async fn host_start_after_a_re_creation_records_the_re_created_binding_unresolved() {
        let scene = Durable::legacy();
        let (original_item, original) = goal(&scene.service, "bound before the move").await;
        let (copy_item, copy) = goal(&scene.service, &original_item.title).await;
        cancel(&scene.service, &original_item).await;

        scene
            .host(AttentionLedgerOptIn::OptedIn)
            .run_attention_ledger_host_start()
            .await
            .expect("the host start");
        scene.assert_closed_unresolved(&copy, &copy_item);
        assert_eq!(scene.row(&original).expect("row").weighing, unresolved());
        scene.assert_nothing_is_eligible(2).await;
    }

    fn rust_sources(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a source directory") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                rust_sources(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }

    /// The part of a source file before its own rows.
    fn shipped_part(text: &str) -> &str {
        text.split_once(
            "\n#[cfg(test)]\n#[allow(clippy::expect_used, clippy::unwrap_used)]\nmod tests {",
        )
        .map_or(text, |(shipped, _)| shipped)
    }

    /// ONE CALLER. The entries are crate-private, so no other crate can name
    /// them. In this crate the host-start seam names the host-start entry on
    /// one line, inside `host_start`, and no other source file names a run,
    /// its writing step or the host-start entry: the only other lines that
    /// do are their own definitions and their calls of each other in this
    /// file.
    #[test]
    fn adoption_is_called_by_the_host_start_seam_and_nothing_else() {
        // The crate's directory as the test process is given it: an
        // archived test run carries no compile-time path.
        let root = Path::new(
            &std::env::var_os("CARGO_MANIFEST_DIR")
                .expect("CARGO_MANIFEST_DIR is set for test processes"),
        )
        .join("src");
        let own = root
            .join("store")
            .join("attention_weighing")
            .join("adoption.rs");
        let seam = root.join("attention_ledger_opt_in.rs");
        let mut files = Vec::new();
        rust_sources(&root, &mut files);
        assert!(files.contains(&own), "this file is among the sources read");
        assert!(files.contains(&seam), "the seam is among the sources read");
        assert!(files.len() > 10, "the crate's sources were read");

        let mut own_lines = Vec::new();
        let mut seam_lines = Vec::new();
        for file in &files {
            let text = std::fs::read_to_string(file).expect("a source file");
            let shipped = if file == &own || file == &seam {
                shipped_part(&text)
            } else {
                text.as_str()
            };
            for line in shipped.lines().map(str::trim) {
                if line.starts_with("//") || !line.contains("adopt_attention_weighing") {
                    continue;
                }
                if file == &own {
                    own_lines.push(line.to_string());
                } else {
                    assert_eq!(file, &seam, "{} names the adoption: {line}", file.display());
                    seam_lines.push(line.to_string());
                }
            }
        }
        own_lines.sort();
        assert_eq!(
            own_lines,
            [
                "AttentionLedgerOptIn::OptedIn => match self.adopt_attention_weighing_ledger() {",
                "fn adopt_attention_weighing_rows(",
                "pub(crate) fn adopt_attention_weighing_ledger(",
                "pub(crate) fn adopt_attention_weighing_ledger_at_host_start(",
                "self.adopt_attention_weighing_rows()",
            ]
        );
        assert_eq!(
            seam_lines,
            ["store.adopt_attention_weighing_ledger_at_host_start(opt_in);"]
        );

        // The seam's line is the body of `host_start`.
        let seam_text = std::fs::read_to_string(&seam).expect("the seam");
        let start = seam_text.find("\nfn host_start(").expect("host_start");
        let end = start + seam_text[start..].find("\n}\n").expect("its end");
        assert!(
            seam_text[start..end]
                .contains("store.adopt_attention_weighing_ledger_at_host_start(opt_in);")
        );
    }
}
