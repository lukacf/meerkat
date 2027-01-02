//! What the weighing ledger holds for one binding, for a reader.
//!
//! One reading of the binding, its item, its ledger row, the ledger's head,
//! the host's witness and the clock, as every weighing call takes it, and
//! the machine's answers for it. All are asked with the module's own
//! classification:
//!
//! - under the host's switch, as the host gave it: whether the machine goes
//!   past the switch at all. While the host has not opted in the machine
//!   answers OptedOut for an Active binding whatever its record says, so
//!   this is asked whether or not the store has a ledger;
//! - with the witness's values as they are stored, handed to the machine
//!   beside the ledger's own counts: whether the host's witness carries the
//!   ledger. The machine answers that for a binding in any phase;
//! - with the switch on and as if the host's witness carried the ledger:
//!   the record's own reading, for a binding that has a row. Whether the
//!   ledger's evidence carries the row is that verdict and nobody else's.
//!
//! Nothing is written: no row, no claim bind, no ledger, and nothing of the
//! witness, which is read with `observed_reading` and never with the
//! `reading` that settles its intents. A store without the ledger, a ledger
//! this binary cannot read, a binding without a row and a row that cannot be
//! read are answers of their own, never an empty success and never an error.

use chrono::{DateTime, Utc};

use super::weighing_scene;
use super::{
    AttentionContinuityReading, AttentionLedgerHeadFacts, AttentionLedgerRow, AttentionLedgerView,
    AttentionReconciliationReceipt, AttentionWeighing, AttentionWriter, ContinuityObservation,
    MemoryLedgerView, WeighingScene, attention_key, classify_weighing, item_key,
    record_verdict_if_carried,
};
#[cfg(not(target_arch = "wasm32"))]
use super::{
    AttentionLedgerError, Connection, ConnectionLedgerView, LedgerHead, SqliteWorkGraphStore,
    ledger_head, ledger_head_facts, params, parse_ledger_row, record_from_name, select_attention,
    select_item, select_ledger_row,
};
use crate::WorkGraphError;
use crate::attention_weighing_view::{
    AttentionContinuityView, AttentionIncompleteEndRecordView, AttentionIncompleteEndsView,
    AttentionMarkedByView, AttentionReconciliationView, AttentionTurnStarts,
    AttentionWeighingReading, AttentionWeighingView, AttentionWitnessView,
};
use crate::store::MemoryWorkGraphStore;
use crate::types::{
    WorkAttentionBinding, WorkAttentionBindingId, WorkItem, WorkItemId, WorkNamespace,
};

/// The ledger as one reading found it, for one binding.
struct LedgerRead<'a> {
    /// The ledger's epoch, `0` where no ledger could be read.
    epoch: u64,
    /// The binding's row, when the ledger could be read and holds one.
    row: Option<&'a AttentionLedgerRow>,
    /// The binding's reconciliation receipts, in the order they were made.
    reconciliations: Vec<AttentionReconciliationView>,
    /// The answer that says why the row could not be read, when it could
    /// not.
    unread: Option<AttentionWeighingView>,
    /// The ledger's head, and what the witness this store handle holds
    /// reads for it (`None`: the handle holds no witness). `None` where no
    /// head could be read.
    head: Option<(
        AttentionLedgerHeadFacts,
        Option<AttentionContinuityReading>,
        super::StoreLevel,
    )>,
}

impl LedgerRead<'_> {
    /// A store whose ledger could not be read, with the answer that says
    /// why.
    fn unread(why: AttentionWeighingView) -> Self {
        Self {
            epoch: 0,
            row: None,
            reconciliations: Vec::new(),
            unread: Some(why),
            head: None,
        }
    }
}

/// Who made the marked write, as the row names it. The row holds a name
/// exactly while its record's marked revision is above zero; the read
/// shows what the row holds and compares nothing.
fn marked_by_view(marked_by: Option<&AttentionWriter>) -> AttentionMarkedByView {
    match marked_by {
        None => AttentionMarkedByView::NotMarked,
        Some(AttentionWriter::Member(owner)) => AttentionMarkedByView::Member {
            owner: owner.clone(),
        },
        Some(AttentionWriter::HostOperator { principal }) => AttentionMarkedByView::HostOperator {
            principal: principal.clone(),
        },
    }
}

/// What the ledger holds for the scene's binding, once the ledger is known
/// to be there and readable. With no row there is nothing to classify: the
/// answer is "no row", which the machine would call "no record".
fn view_of(
    scene: &WeighingScene,
    row: Option<&AttentionLedgerRow>,
    reconciliations: Vec<AttentionReconciliationView>,
) -> Result<AttentionWeighingView, WorkGraphError> {
    let Some(row) = row else {
        return Ok(AttentionWeighingView::NoRow);
    };
    // The record's own reading: the verdict with the host's switch on and
    // as if the host's witness carried the ledger. The module's own entry
    // gives it for the scene's record, which is this row's; no act is built
    // on it.
    let verdict = record_verdict_if_carried(scene)?;
    // Every member of the record is named: one added later does not pass
    // through this read unseen. Not shown by this read: the claim the
    // record is bound to, the revision the started turn's own writes
    // reached, and the two depths of the exchange.
    let AttentionWeighing {
        record,
        weighed_item_revision,
        bound_claimed_at_utc_ms: _,
        starts,
        started_claimed_at_utc_ms,
        incomplete_end_starts,
        marked_item_revision,
        started_over_record,
        started_over_item_revision,
        own_writes_through_item_revision: _,
        exchange_depth: _,
        exchange_owed_depth: _,
        dependency: _,
    } = row.weighing;
    Ok(AttentionWeighingView::row(
        record,
        starts,
        weighed_item_revision,
        started_claimed_at_utc_ms,
        incomplete_end_starts,
        marked_item_revision,
        marked_by_view(row.marked_by.as_ref()),
        started_over_record,
        started_over_item_revision,
        row.row_revision,
        verdict,
        reconciliations,
    ))
}

/// Whether the host's witness carries the ledger: the head's and the
/// witness's raw values, and the machine's answer for them. The machine is
/// handed the witness's values as they are stored beside the ledger's own
/// two counts, with the input every act hands them with
/// (`ObserveAttentionContinuity`), and its answer is shown; a handle that
/// holds no witness names nothing, as it does for a decision.
///
/// One answer is the witness's own and not the machine's: while the
/// witness was told of a resolution it has not counted, its reading that
/// settles nothing names nothing and says so with its own member, carrying
/// its own epoch. That word is taken only at the ledger's epoch, by the
/// module's one comparison for it (`not_settled_yet_at`), with the epoch
/// of the head read in the same snapshot: there the next
/// settling act counts the resolution, and the view shows the word in the
/// place of "not carried". In another epoch no settling reading settles
/// the announcement, and the machine's answer stands. Nothing here
/// compares a count or an epoch to find it.
fn continuity_of(
    scene: &WeighingScene,
    head: &AttentionLedgerHeadFacts,
    witness: Option<AttentionContinuityReading>,
    store: super::StoreLevel,
) -> Result<AttentionContinuityView, WorkGraphError> {
    // The store's event sequence and the ledger's record of it go to the
    // machine with the rest: a store written past the ledger is shown as
    // not carried, as every act answers it.
    let observed = scene.clone().with_continuity(ContinuityObservation {
        reading: witness.unwrap_or(AttentionContinuityReading::names_nothing()),
        ledger_starts: head.committed_starts,
        ledger_resolutions: head.committed_resolutions,
        store,
    })?;
    // Every member of the witness's reading is named: one added later does
    // not pass through this read unseen.
    let (witness, not_settled_yet) = match witness {
        None => (AttentionWitnessView::NotHeld, false),
        Some(
            reading @ AttentionContinuityReading {
                names_ledger,
                epoch,
                starts,
                resolutions,
                // The witness's word: read below, through the module's
                // one comparison.
                announcement_outstanding: _,
            },
        ) => (
            AttentionWitnessView::Held {
                names_ledger,
                epoch,
                starts,
                resolutions,
            },
            reading.not_settled_yet_at(head.epoch),
        ),
    };
    Ok(AttentionContinuityView::read(
        head.epoch,
        head.committed_starts,
        head.committed_resolutions,
        head.enrolled,
        witness,
        crate::AttentionContinuityVerdict::of(
            not_settled_yet,
            observed.continuity_carried,
            observed.continuity_cause,
        ),
    ))
}

/// One reading, answered.
fn answer(
    binding: &WorkAttentionBinding,
    item: &WorkItem,
    ledger: LedgerRead<'_>,
    readiness: impl FnOnce() -> Result<bool, WorkGraphError>,
    turn_starts_enabled: bool,
    now: DateTime<Utc>,
) -> Result<AttentionWeighingReading, WorkGraphError> {
    let mut scene = weighing_scene(binding, item, ledger.row, ledger.epoch, now)?;
    if scene.weighing.dependency.pending() {
        scene.dependency_ready = readiness()?;
    }
    // The machine's answer under the host's switch, for the record as it
    // was read (no record where there is none to read). Only whether the
    // machine went past the switch is taken from it.
    let turn_starts = AttentionTurnStarts::of(classify_weighing(
        &scene,
        scene.weighing,
        turn_starts_enabled,
    )?);
    let continuity = match &ledger.head {
        Some((head, witness, store)) => continuity_of(&scene, head, *witness, *store)?,
        None => AttentionContinuityView::NoHead,
    };
    let ledger = match ledger.unread {
        Some(unread) => unread,
        None => view_of(&scene, ledger.row, ledger.reconciliations)?,
    };
    Ok(AttentionWeighingReading {
        turn_starts,
        ledger,
        continuity,
    })
}

fn reconciliation_view(receipt: &AttentionReconciliationReceipt) -> AttentionReconciliationView {
    // Every member of the receipt is named. The binding and the item are
    // the ones the read was asked for.
    let AttentionReconciliationReceipt {
        binding_id: _,
        item_id: _,
        item_revision,
        starts,
        reconciled_from,
        acknowledged_incomplete_end_starts,
        kept_marked_item_revision,
        principal,
        reason,
        at,
    } = receipt;
    AttentionReconciliationView::new(
        *item_revision,
        *starts,
        *reconciled_from,
        *acknowledged_incomplete_end_starts,
        *kept_marked_item_revision,
        principal.clone(),
        reason.clone(),
        *at,
    )
}

/// The receipts of one binding's reconciliations, in the order they were
/// made, read in the snapshot its row is read in. The ledger's own read of
/// its receipts (`attention_reconciliations`) reads every receipt of the
/// file through a connection of its own; this reads one binding's by the
/// table's key, and builds the same receipt.
#[cfg(not(target_arch = "wasm32"))]
fn select_reconciliations(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    binding_id: &WorkAttentionBindingId,
) -> Result<Vec<AttentionReconciliationView>, WorkGraphError> {
    let store_error = |error: &dyn std::fmt::Display| WorkGraphError::Store(error.to_string());
    let mut statement = conn
        .prepare(
            "SELECT item_id, item_revision, starts, reconciled_from,
                    acknowledged_incomplete_end_starts, kept_marked_item_revision,
                    principal, reason, at_utc
               FROM workgraph_attention_weighing_reconciliation
              WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3
              ORDER BY row_revision ASC",
        )
        .map_err(|error| store_error(&error))?;
    let rows = statement
        .query_map(
            params![realm_id, namespace.as_str(), binding_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                ))
            },
        )
        .map_err(|error| store_error(&error))?;
    let mut receipts = Vec::new();
    for row in rows {
        let (
            item_id,
            item_revision,
            starts,
            reconciled_from,
            acknowledged,
            kept_marked,
            principal,
            reason,
            at,
        ) = row.map_err(|error| store_error(&error))?;
        // A receipt whose stored time cannot be read is a store error,
        // never a receipt without a time: the ledger's own read of its
        // receipts answers the same.
        let at = DateTime::parse_from_rfc3339(&at)
            .map_err(|error| store_error(&error))?
            .with_timezone(&Utc);
        receipts.push(reconciliation_view(&AttentionReconciliationReceipt {
            binding_id: binding_id.as_str().to_string(),
            item_id,
            item_revision: u64::try_from(item_revision).map_err(|error| store_error(&error))?,
            starts: u64::try_from(starts).map_err(|error| store_error(&error))?,
            reconciled_from: record_from_name(&reconciled_from)?,
            acknowledged_incomplete_end_starts: u64::try_from(acknowledged)
                .map_err(|error| store_error(&error))?,
            kept_marked_item_revision: u64::try_from(kept_marked)
                .map_err(|error| store_error(&error))?,
            principal,
            reason,
            at,
        }));
    }
    Ok(receipts)
}

/// What one row adds to the list of records that carry an unacknowledged
/// incomplete end: the row's view when its stored marker is not 0, nothing
/// otherwise. The marker is the one member asked; every member of the
/// record is named, so one added later does not pass through unseen.
fn incomplete_end_of(
    binding_id: &WorkAttentionBindingId,
    row: &AttentionLedgerRow,
) -> Result<Option<AttentionIncompleteEndRecordView>, WorkGraphError> {
    let AttentionWeighing {
        record,
        weighed_item_revision,
        bound_claimed_at_utc_ms: _,
        starts,
        started_claimed_at_utc_ms: _,
        incomplete_end_starts,
        marked_item_revision,
        // What a start under the marker was made over is the goal status
        // read's for the named binding.
        started_over_record: _,
        started_over_item_revision: _,
        // Neither are the started turn's own writes and the two depths of
        // the exchange: they are no part of this list.
        own_writes_through_item_revision: _,
        exchange_depth: _,
        exchange_owed_depth: _,
        dependency: _,
    } = row.weighing;
    if incomplete_end_starts == 0 {
        return Ok(None);
    }
    Ok(Some(AttentionIncompleteEndRecordView::new(
        binding_id.clone(),
        WorkItemId::new(row.item_id.clone())?,
        record,
        starts,
        weighed_item_revision,
        incomplete_end_starts,
        marked_item_revision,
        marked_by_view(row.marked_by.as_ref()),
        row.epoch,
    )))
}

impl MemoryWorkGraphStore {
    /// The records of one realm and namespace that carry an unacknowledged
    /// incomplete end, read under the store's one lock.
    pub(crate) async fn attention_incomplete_ends(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<AttentionIncompleteEndsView, WorkGraphError> {
        let guard = self.inner.read().await;
        let Some(ledger_epoch) = guard.attention_ledger_epoch else {
            return Ok(AttentionIncompleteEndsView::NoLedger);
        };
        let mut records = Vec::new();
        for ((row_realm, row_namespace, binding_id), row) in &guard.attention_weighing {
            if row_realm != realm_id || row_namespace != namespace {
                continue;
            }
            if let Some(record) = incomplete_end_of(binding_id, row)? {
                records.push(record);
            }
        }
        records.sort_by(|a, b| a.binding_id.cmp(&b.binding_id));
        Ok(AttentionIncompleteEndsView::Read {
            ledger_epoch,
            records,
            // The memory store holds its rows as records: none is unreadable.
            unreadable_rows: Vec::new(),
        })
    }

    /// The reading for one binding, taken under the store's one lock at the
    /// store's clock.
    pub(crate) async fn attention_weighing_reading(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        turn_starts_enabled: bool,
    ) -> Result<AttentionWeighingReading, WorkGraphError> {
        let guard = self.inner.read().await;
        let now = Utc::now();
        let key = attention_key(realm_id, namespace, binding_id);
        let binding =
            guard
                .attention
                .get(&key)
                .ok_or_else(|| WorkGraphError::AttentionNotFound {
                    realm_id: realm_id.to_string(),
                    namespace: namespace.clone(),
                    binding_id: binding_id.clone(),
                })?;
        let work_ref = &binding.work_ref;
        let item = guard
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
        let ledger = match guard.attention_ledger_epoch {
            None => LedgerRead::unread(AttentionWeighingView::NoLedger),
            Some(epoch) => {
                let view = MemoryLedgerView { state: &guard };
                LedgerRead {
                    epoch,
                    row: guard.attention_weighing.get(&key),
                    // The receipts of this binding, read under the same
                    // lock as its row. The memory store keeps them without
                    // a scope, so the binding and its item name them.
                    reconciliations: guard
                        .attention_reconciliations
                        .iter()
                        .filter(|receipt| {
                            receipt.binding_id == binding_id.as_str()
                                && receipt.item_id == work_ref.item_id.as_str()
                        })
                        .map(reconciliation_view)
                        .collect(),
                    unread: None,
                    head: Some((
                        view.head(),
                        guard
                            .attention_continuity_witness
                            .as_ref()
                            .map(|witness| witness.observed_reading(&view)),
                        guard.store_level(),
                    )),
                }
            }
        };
        answer(
            binding,
            item,
            ledger,
            || guard.dependency_ready_now(item, now),
            turn_starts_enabled,
            now,
        )
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl SqliteWorkGraphStore {
    /// The records of one realm and namespace that carry an unacknowledged
    /// incomplete end, read in one snapshot of the file through a read-only
    /// connection. The rows are read by the ledger's own row parser; a row
    /// it cannot read is named, never skipped.
    pub(crate) fn attention_incomplete_ends(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<AttentionIncompleteEndsView, WorkGraphError> {
        self.with_observation(|conn| {
            let ledger_epoch = match ledger_head(conn) {
                LedgerHead::Absent => return Ok(AttentionIncompleteEndsView::NoLedger),
                LedgerHead::UnknownVersion { version } => {
                    return Ok(AttentionIncompleteEndsView::UnknownLedgerVersion { version });
                }
                LedgerHead::Earlier { version } => {
                    return Ok(AttentionIncompleteEndsView::EarlierLedgerVersion { version });
                }
                LedgerHead::Unreadable { detail } => {
                    tracing::warn!(
                        detail = %detail,
                        "the attention weighing ledger's head cannot be read; the reader is told so"
                    );
                    return Ok(AttentionIncompleteEndsView::UnreadableLedger);
                }
                LedgerHead::Current { epoch } => epoch,
            };
            let store_error =
                |error: &dyn std::fmt::Display| WorkGraphError::Store(error.to_string());
            let mut statement = conn
                .prepare(
                    "SELECT binding_id, item_id, target_key, epoch, row_revision, weighing_json,
                            marked_by_json
                       FROM workgraph_attention_weighing
                      WHERE realm_id = ?1 AND namespace = ?2
                      ORDER BY binding_id ASC",
                )
                .map_err(|error| store_error(&error))?;
            let rows = statement
                .query_map(params![realm_id, namespace.as_str()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        (
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)?,
                            row.get::<_, i64>(4)?,
                            row.get::<_, String>(5)?,
                            row.get::<_, Option<String>>(6)?,
                        ),
                    ))
                })
                .map_err(|error| store_error(&error))?;
            let mut records = Vec::new();
            let mut unreadable_rows = Vec::new();
            for row in rows {
                let (binding_id, raw) = row.map_err(|error| store_error(&error))?;
                let parsed = WorkAttentionBindingId::new(binding_id.clone())
                    .map_err(|error| error.to_string())
                    .and_then(|id| parse_ledger_row(&binding_id, raw).map(|row| (id, row)));
                match parsed {
                    Ok((id, row)) => {
                        if let Some(record) = incomplete_end_of(&id, &row)? {
                            records.push(record);
                        }
                    }
                    Err(detail) => {
                        tracing::warn!(
                            binding_id = %binding_id,
                            detail = %detail,
                            "attention weighing row cannot be read; the reader is told so"
                        );
                        unreadable_rows.push(binding_id);
                    }
                }
            }
            Ok(AttentionIncompleteEndsView::Read {
                ledger_epoch,
                records,
                unreadable_rows,
            })
        })
    }

    /// The reading for one binding, taken in one snapshot of the file
    /// through a read-only connection.
    pub(crate) fn attention_weighing_reading_at(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        turn_starts_enabled: bool,
        clock: super::WeighingClock,
    ) -> Result<AttentionWeighingReading, WorkGraphError> {
        self.with_observation(|conn| {
            let now = clock.sample();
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
            let row;
            let ledger = match ledger_head(conn) {
                LedgerHead::Absent => LedgerRead::unread(AttentionWeighingView::NoLedger),
                LedgerHead::UnknownVersion { version } => {
                    LedgerRead::unread(AttentionWeighingView::UnknownLedgerVersion { version })
                }
                LedgerHead::Earlier { version } => {
                    LedgerRead::unread(AttentionWeighingView::EarlierLedgerVersion { version })
                }
                LedgerHead::Unreadable { detail } => {
                    tracing::warn!(
                        binding_id = %binding_id,
                        detail = %detail,
                        "the attention weighing ledger's head cannot be read; the reader is told so"
                    );
                    LedgerRead::unread(AttentionWeighingView::UnreadableLedger)
                }
                LedgerHead::Current { epoch } => {
                    let head = match ledger_head_facts(conn) {
                        Ok(head) => head,
                        Err(AttentionLedgerError::Store(error)) => return Err(*error),
                        Err(other) => {
                            return Err(WorkGraphError::Store(format!(
                                "the read of the attention weighing ledger's head answered {other:?}"
                            )));
                        }
                    };
                    // The witness's values as they are stored: a read
                    // settles none of its intents.
                    let witness = self.attention_continuity_witness().map(|witness| {
                        witness.observed_reading(&ConnectionLedgerView {
                            conn,
                            head: head.clone(),
                        })
                    });
                    let head = Some((head, witness, super::store_level_in(conn)?));
                    match select_ledger_row(conn, realm_id, namespace, binding_id.as_str()) {
                        Ok(found) => {
                            row = found;
                            LedgerRead {
                                epoch,
                                row: row.as_ref(),
                                reconciliations: if row.is_some() {
                                    select_reconciliations(conn, realm_id, namespace, binding_id)?
                                } else {
                                    Vec::new()
                                },
                                unread: None,
                                head,
                            }
                        }
                        Err(AttentionLedgerError::UnreadableRow { detail, .. }) => {
                            tracing::warn!(
                                binding_id = %binding_id,
                                detail = %detail,
                                "attention weighing row cannot be read; the reader is told so"
                            );
                            LedgerRead {
                                epoch,
                                row: None,
                                reconciliations: Vec::new(),
                                unread: Some(AttentionWeighingView::UnreadableRow),
                                head,
                            }
                        }
                        Err(AttentionLedgerError::Store(error)) => return Err(*error),
                        Err(other) => {
                            return Err(WorkGraphError::Store(format!(
                                "the read of attention binding {binding_id}'s weighing row answered {other:?}"
                            )));
                        }
                    }
                }
            };
            answer(&binding, &item, ledger, || super::dependency_ready_tx(conn, &item, now), turn_starts_enabled, now)
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;

    use chrono::{DateTime, Utc};
    use serde_json::json;

    use super::super::{
        AttentionAttemptId, AttentionContinuityReading, AttentionContinuityWitness,
        AttentionLedgerCreation, AttentionLedgerError, AttentionLedgerHeadFacts,
        AttentionLedgerRow, AttentionLedgerView, AttentionReconciliation, AttentionTurnEnd,
        AttentionTurnStartDecision, AttentionTurnStartOffer, AttentionWriteAttribution,
        AttentionWriter, attention_dsl, attention_key,
    };
    use crate::{
        AttentionContinuityVerdict, AttentionContinuityView, AttentionDelegatedAuthority,
        AttentionIncompleteEndRecordView, AttentionIncompleteEndsView, AttentionLedgerEvidence,
        AttentionMarkedByView, AttentionProjectionPolicy, AttentionReconciliationView,
        AttentionTurnStarts, AttentionWeighingReading, AttentionWeighingRecordValue,
        AttentionWeighingVerdictValue, AttentionWeighingView, AttentionWitnessView,
        BreakGlassAttentionReassignRequest, ClaimWorkItemRequest, DisabledWorkGraphStore,
        GoalAttentionStatus, GoalAttentionTarget, GoalCreateRequest, GoalStatusRequest,
        MemoryWorkGraphStore, SqliteWorkGraphStore, UpdateWorkItemRequest, WorkAttentionBinding,
        WorkAttentionMode, WorkCompletionPolicy, WorkGraphError, WorkGraphService, WorkGraphStore,
        WorkItem, WorkNamespace, WorkOwner, WorkOwnerKey, WorkOwnerKind,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Memory,
        Sqlite,
    }

    /// A host's continuity witness that keeps what it is told, in memory:
    /// enrolled by the ledger's creation, it carries the ledger through
    /// every start and resolution the rows make. It keeps the count of
    /// resolutions the ledger announced beside the count it was told were
    /// committed: a row can make it lose one such telling, as when the
    /// process dies between the ledger's commit and the witness's count.
    /// Its reading that settles nothing then names nothing and says so;
    /// its settling reading counts the resolution the ledger holds.
    #[derive(Default)]
    struct Witness {
        kept: std::sync::Mutex<Option<(String, AttentionContinuityReading)>>,
        /// The count of resolutions the ledger announced.
        announced: std::sync::atomic::AtomicU64,
        /// Whether the next telling of a committed resolution is lost.
        loses_the_next_count: std::sync::atomic::AtomicBool,
        /// Whether the next seating on a restored ledger is refused.
        refuses_the_next_reseat: std::sync::atomic::AtomicBool,
        /// How often the ledger asked for the reading that settles intents.
        settling_readings: std::sync::atomic::AtomicUsize,
    }

    impl Witness {
        fn kept(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading {
            match self.kept.lock().unwrap().as_ref() {
                Some((identity, reading)) if *identity == ledger.head().store_identity => *reading,
                _ => AttentionContinuityReading::names_nothing(),
            }
        }

        fn keep(&self, change: impl FnOnce(&mut AttentionContinuityReading)) {
            if let Some((_, reading)) = self.kept.lock().unwrap().as_mut() {
                change(reading);
            }
        }

        /// The witness as a copy of the state put back would leave it
        /// behind: it knows of one start more than the ledger holds.
        fn is_ahead_by_a_start(&self) {
            self.keep(|reading| reading.starts += 1);
        }

        /// The next resolution is committed by the ledger and its count
        /// never reaches the witness.
        fn loses_the_next_count(&self) {
            self.loses_the_next_count
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }

        /// The next declared restore raises the ledger's epoch and is cut
        /// before the witness is seated again.
        fn refuses_the_next_reseat(&self) {
            self.refuses_the_next_reseat
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }

        fn announced(&self) -> u64 {
            self.announced.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn settling_readings(&self) -> usize {
            self.settling_readings
                .load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl AttentionContinuityWitness for Witness {
        fn reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading {
            self.settling_readings
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // The ledger holds exactly what was announced: a resolution it
            // committed and the witness had not counted is counted now.
            let announced = self.announced();
            if ledger.head().committed_resolutions == announced {
                self.keep(|reading| reading.resolutions = announced);
            }
            self.kept(ledger)
        }

        fn observed_reading(&self, ledger: &dyn AttentionLedgerView) -> AttentionContinuityReading {
            let kept = self.kept(ledger);
            if kept.names_ledger && self.announced() > kept.resolutions {
                // Told of a resolution and not counted yet: nothing is
                // named for this moment, and the reading says why, with
                // the witness's own epoch. Whether that is the ledger's
                // epoch is the read's comparison.
                return AttentionContinuityReading {
                    announcement_outstanding: true,
                    epoch: kept.epoch,
                    ..AttentionContinuityReading::names_nothing()
                };
            }
            kept
        }

        fn intend_start(&self, _: &AttentionAttemptId, _: u64) -> Result<(), String> {
            Ok(())
        }

        fn start_committed(&self, _: &AttentionAttemptId, starts: u64) -> Result<(), String> {
            self.keep(|reading| reading.starts = starts);
            Ok(())
        }

        fn start_not_committed(&self, _: &AttentionAttemptId) {}

        fn intend_resolution(&self, resolutions_after: u64) -> Result<(), String> {
            self.announced
                .store(resolutions_after, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        fn resolutions_committed(&self, resolutions: u64) -> Result<(), String> {
            if self
                .loses_the_next_count
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err("the row lost this count".to_string());
            }
            self.keep(|reading| reading.resolutions = resolutions);
            Ok(())
        }

        fn resolution_not_committed(&self, resolutions_after: u64) {
            self.announced.store(
                resolutions_after.saturating_sub(1),
                std::sync::atomic::Ordering::SeqCst,
            );
        }

        fn enroll(&self, store_identity: &str) -> Result<(), String> {
            *self.kept.lock().unwrap() = Some((
                store_identity.to_string(),
                AttentionContinuityReading {
                    names_ledger: true,
                    epoch: 1,
                    starts: 0,
                    resolutions: 0,
                    announcement_outstanding: false,
                },
            ));
            self.announced.store(0, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        fn reseat(&self, head: &AttentionLedgerHeadFacts) -> Result<(), String> {
            if self
                .refuses_the_next_reseat
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err("the row cut this restore".to_string());
            }
            *self.kept.lock().unwrap() = Some((
                head.store_identity.clone(),
                AttentionContinuityReading {
                    names_ledger: true,
                    epoch: head.epoch,
                    starts: head.committed_starts,
                    resolutions: head.committed_resolutions,
                    announcement_outstanding: false,
                },
            ));
            self.announced.store(
                head.committed_resolutions,
                std::sync::atomic::Ordering::SeqCst,
            );
            Ok(())
        }
    }

    const BOTH: [Kind; 2] = [Kind::Memory, Kind::Sqlite];

    enum Backing {
        Memory(Arc<MemoryWorkGraphStore>),
        Sqlite {
            store: Arc<SqliteWorkGraphStore>,
            dir: tempfile::TempDir,
        },
    }

    /// One store (in memory, or a file in a temporary directory) and the
    /// service over it. Every row reads through `WorkGraphService`.
    struct Bench {
        backing: Backing,
        service: WorkGraphService,
        /// The witness the store handle holds, when it holds one.
        witness: Option<Arc<Witness>>,
    }

    /// A member that is not the binding's target, by its owner key.
    fn another_member() -> WorkOwnerKey {
        WorkOwnerKey::new(WorkOwnerKind::Agent, "another-member").expect("an owner key")
    }

    /// The time the rows give a receipt they compare whole: see
    /// `Bench::status`.
    const NO_TIME: DateTime<Utc> = DateTime::UNIX_EPOCH;

    /// A store file as a host that ran this crate before the ledger's
    /// version 2 left it, byte for byte (the ledger owner's fixture): its
    /// ledger is of version 1 and holds, among its bindings, one whose
    /// start was reconciled, with the receipt that build wrote.
    const LEDGER_FILE_OF_VERSION_1: &[u8] =
        include_bytes!("../../../tests/data/attention_weighing_ledger_v1/workgraph.sqlite");
    const RECONCILED_IN_THE_VERSION_1_FILE: &str = "attention_01a22897-f592-70a1-a4b6-6740d033bf29";

    fn session_target() -> GoalAttentionTarget {
        GoalAttentionTarget::Session {
            session_id: meerkat_core::SessionId::new(),
        }
    }

    impl Bench {
        /// A new store. With `ledger` it gets its weighing ledger before
        /// anything is written to it.
        async fn new(kind: Kind, ledger: bool) -> Self {
            Self::made(kind, ledger, Some(Arc::new(Witness::default()))).await
        }

        /// A store with its ledger whose handle holds no witness: the
        /// ledger is created closed.
        async fn without_a_witness(kind: Kind) -> Self {
            Self::made(kind, true, None).await
        }

        /// A store over a copy of a file an earlier build of this crate
        /// left: its ledger is of version 1, and nothing here creates,
        /// starts or migrates it.
        fn over_the_version_1_file() -> Self {
            let dir = tempfile::tempdir().expect("temporary directory");
            std::fs::write(
                dir.path().join("workgraph.sqlite"),
                LEDGER_FILE_OF_VERSION_1,
            )
            .expect("the copy");
            let store = Arc::new(
                SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite")).expect("open"),
            );
            let witness = Arc::new(Witness::default());
            store
                .hold_attention_continuity_witness(witness.clone())
                .expect("the witness");
            let service =
                WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
            Self {
                backing: Backing::Sqlite { store, dir },
                service,
                witness: Some(witness),
            }
        }

        async fn made(kind: Kind, ledger: bool, witness: Option<Arc<Witness>>) -> Self {
            let created = if witness.is_some() {
                AttentionLedgerCreation::CreatedEnrolled
            } else {
                AttentionLedgerCreation::CreatedClosed {
                    witness_refusal: None,
                }
            };
            match kind {
                Kind::Memory => {
                    let store = Arc::new(MemoryWorkGraphStore::new());
                    if let Some(witness) = &witness {
                        store
                            .hold_attention_continuity_witness(witness.clone())
                            .await;
                    }
                    if ledger {
                        assert_eq!(store.ensure_attention_weighing_ledger().await, created);
                    }
                    let service = WorkGraphService::with_scope(
                        store.clone(),
                        "realm",
                        WorkNamespace::default(),
                    );
                    Self {
                        backing: Backing::Memory(store),
                        service,
                        witness,
                    }
                }
                Kind::Sqlite => {
                    let dir = tempfile::tempdir().expect("temporary directory");
                    let store = Arc::new(
                        SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite"))
                            .expect("open"),
                    );
                    if let Some(witness) = &witness {
                        store
                            .hold_attention_continuity_witness(witness.clone())
                            .expect("the witness");
                    }
                    if ledger {
                        assert_eq!(
                            store
                                .ensure_attention_weighing_ledger()
                                .expect("the ledger"),
                            created
                        );
                    }
                    let service = WorkGraphService::with_scope(
                        store.clone(),
                        "realm",
                        WorkNamespace::default(),
                    );
                    Self {
                        backing: Backing::Sqlite { store, dir },
                        service,
                        witness,
                    }
                }
            }
        }

        /// A service over the same store whose grant is another realm's.
        fn service_of_another_realm(&self) -> WorkGraphService {
            match &self.backing {
                Backing::Memory(store) => WorkGraphService::with_scope(
                    store.clone(),
                    "elsewhere",
                    WorkNamespace::default(),
                ),
                Backing::Sqlite { store, .. } => WorkGraphService::with_scope(
                    store.clone(),
                    "elsewhere",
                    WorkNamespace::default(),
                ),
            }
        }

        /// The store, as the service holds it.
        fn store(&self) -> Arc<dyn WorkGraphStore> {
            match &self.backing {
                Backing::Memory(store) => store.clone(),
                Backing::Sqlite { store, .. } => store.clone(),
            }
        }

        /// The store's own reading under the host's switch as given, where
        /// this bench's service, which the host gave no statement, hands
        /// it off.
        async fn reading(
            &self,
            binding: &WorkAttentionBinding,
            turn_starts_enabled: bool,
        ) -> AttentionWeighingReading {
            self.store()
                .read_attention_weighing(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    turn_starts_enabled,
                )
                .await
                .expect("a reading")
        }

        /// The store's file, when it has one.
        fn file(&self) -> Option<std::path::PathBuf> {
            match &self.backing {
                Backing::Sqlite { dir, .. } => Some(dir.path().join("workgraph.sqlite")),
                Backing::Memory(_) => None,
            }
        }

        /// A plain connection to the file, for what no store method does.
        fn raw(&self) -> rusqlite::Connection {
            rusqlite::Connection::open(self.file().expect("a store over a file"))
                .expect("a plain connection")
        }

        async fn goal(&self, title: &str) -> (WorkItem, WorkAttentionBinding) {
            // Made by its own target: the service carries the target's key
            // as its commit origin, so the binding begins baselined.
            let target = session_target();
            let goal = self
                .service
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

        /// The authorized read: the goal status of the binding. A receipt's
        /// time is the store's clock reading for its act; the rows compare
        /// whole receipts, so it is set aside here (`NO_TIME`) and read by
        /// the one row that is about it, through `status_as_read`.
        async fn status(&self, binding: &WorkAttentionBinding) -> GoalAttentionStatus {
            let mut status = self.status_as_read(binding).await;
            if let Some(AttentionWeighingView::Row {
                reconciliations, ..
            }) = status.attention_weighing.as_mut()
            {
                for receipt in reconciliations {
                    receipt.at = NO_TIME;
                }
            }
            status
        }

        /// The goal status of the binding, exactly as the service answers.
        async fn status_as_read(&self, binding: &WorkAttentionBinding) -> GoalAttentionStatus {
            self.service
                .goal_attention_status(GoalStatusRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("goal status")
        }

        async fn view(&self, binding: &WorkAttentionBinding) -> AttentionWeighingView {
            self.status(binding)
                .await
                .attention_weighing
                .expect("this service always answers the ledger read")
        }

        /// The authorized list: the records of this service's realm and
        /// namespace that carry an unacknowledged incomplete end.
        async fn incomplete_ends(&self) -> AttentionIncompleteEndsView {
            self.service
                .attention_incomplete_ends(None, None)
                .await
                .expect("the list")
        }

        /// A write that raises the item's revision and keeps its claim.
        async fn move_item(&self, item: &WorkItem) -> WorkItem {
            self.service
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
                .expect("update")
        }

        /// Claim the item under the binding's target, for an hour.
        async fn claim_for(&self, binding: &WorkAttentionBinding, item: &WorkItem) -> WorkItem {
            let owner = WorkOwner::new(binding.target.owner_key().expect("target key"));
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

        /// The break-glass reassign: the replaced binding and its
        /// replacement.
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

        /// The row as the ledger's own read gives it.
        async fn row(&self, binding: &WorkAttentionBinding) -> Option<AttentionLedgerRow> {
            let (realm_id, namespace) = (&binding.work_ref.realm_id, &binding.work_ref.namespace);
            match &self.backing {
                Backing::Memory(store) => {
                    store
                        .attention_ledger_row(realm_id, namespace, &binding.binding_id)
                        .await
                }
                Backing::Sqlite { store, .. } => store
                    .attention_ledger_row(realm_id, namespace, &binding.binding_id)
                    .expect("the ledger's read"),
            }
        }

        /// Offer a turn start, as the caller of a decision will.
        async fn offer_start(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
        ) -> AttentionTurnStartDecision {
            let (realm_id, namespace) = (&binding.work_ref.realm_id, &binding.work_ref.namespace);
            let offer = AttentionTurnStartOffer {
                expected_binding_revision: binding.machine_state.revision,
                projected_item_revision: item.revision,
                offered_starts,
                handover_target: "session:the-row".to_string(),
                turn_starts_enabled: true,
            };
            match &self.backing {
                Backing::Memory(store) => store
                    .decide_attention_turn_start(realm_id, namespace, &binding.binding_id, offer)
                    .await
                    .expect("decision"),
                Backing::Sqlite { store, .. } => store
                    .decide_attention_turn_start_at(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        offer,
                        Utc::now(),
                    )
                    .expect("decision"),
            }
        }

        /// Record the completion of the start offered under `offered_starts`.
        async fn complete(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
        ) {
            let (realm_id, namespace) = (&binding.work_ref.realm_id, &binding.work_ref.namespace);
            match &self.backing {
                Backing::Memory(store) => store
                    .complete_attention_turn(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        item.revision,
                        offered_starts,
                        // The rows' turns write nothing: the turn weighed
                        // through the revision it was started at.
                        item.revision,
                    )
                    .await
                    .map(|_| ()),
                Backing::Sqlite { store, .. } => store
                    .complete_attention_turn(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        item.revision,
                        offered_starts,
                        // The rows' turns write nothing: the turn weighed
                        // through the revision it was started at.
                        item.revision,
                    )
                    .map(|_| ()),
            }
            .expect("completion");
        }

        /// The granted, attributed reconciliation of the binding's attempt
        /// `offered_starts`, fenced by the item's revision.
        async fn reconcile(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
            reason: &str,
        ) {
            self.reconcile_saying(binding, item, offered_starts, reason, false)
                .await;
        }

        /// The same act, with the actor's own word that it acknowledges
        /// the incomplete end of the start counted `offered_starts`.
        async fn acknowledge_incomplete_end(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
            reason: &str,
        ) {
            self.reconcile_saying(binding, item, offered_starts, reason, true)
                .await;
        }

        async fn reconcile_saying(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
            reason: &str,
            acknowledges_incomplete_end: bool,
        ) {
            let (realm_id, namespace) = (&binding.work_ref.realm_id, &binding.work_ref.namespace);
            let reconciliation = AttentionReconciliation {
                expected_binding_revision: binding.machine_state.revision,
                fenced_item_revision: item.revision,
                offered_starts,
                grant: attention_dsl::AttentionReconciliationGrant::HostOperator,
                scope: attention_dsl::AttentionReconciliationScope::NamedRecord,
                acknowledges_incomplete_end,
                principal: "operator".to_string(),
                reason: reason.to_string(),
            };
            match &self.backing {
                Backing::Memory(store) => store
                    .reconcile_attention_weighing(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        &reconciliation,
                    )
                    .await
                    .map(|_| ()),
                Backing::Sqlite { store, .. } => store
                    .reconcile_attention_weighing_at(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        &reconciliation,
                        Utc::now(),
                    )
                    .map(|_| ()),
            }
            .expect("reconciliation");
        }

        /// Record that the run of the start offered under `offered_starts`
        /// ended without completing after a request was staged, as its
        /// caller reads it from the runtime's receipt of that start.
        async fn end_incomplete(
            &self,
            binding: &WorkAttentionBinding,
            item: &WorkItem,
            offered_starts: u64,
        ) {
            let (realm_id, namespace) = (&binding.work_ref.realm_id, &binding.work_ref.namespace);
            let end = AttentionTurnEnd {
                item_revision: item.revision,
                offered_starts,
                terminal: attention_dsl::AttentionRunTerminal::EndedWithoutCompleting,
                stage_attempts: 1,
                receipt_names_the_start: true,
            };
            match &self.backing {
                Backing::Memory(store) => store
                    .record_attention_turn_ended(realm_id, namespace, &binding.binding_id, &end)
                    .await
                    .map(|_| ()),
                Backing::Sqlite { store, .. } => store
                    .record_attention_turn_ended(realm_id, namespace, &binding.binding_id, &end)
                    .map(|_| ()),
            }
            .expect("the incomplete end");
        }

        /// Mark a write by `writer`, a named writer other than the
        /// binding's own target, at the item's revision, through the
        /// ledger's own mark entry.
        async fn mark_anothers_write(
            &self,
            binding: &WorkAttentionBinding,
            writer: AttentionWriter,
        ) {
            let (realm_id, namespace) = (&binding.work_ref.realm_id, &binding.work_ref.namespace);
            let written_by = AttentionWriteAttribution::AnotherThanAPursuer { writer };
            match &self.backing {
                Backing::Memory(store) => store
                    .mark_attention_unweighed(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        binding.machine_state.revision,
                        written_by,
                    )
                    .await
                    .map(|_| ()),
                Backing::Sqlite { store, .. } => store
                    .mark_attention_unweighed_at(
                        realm_id,
                        namespace,
                        &binding.binding_id,
                        binding.machine_state.revision,
                        written_by,
                        Utc::now(),
                    )
                    .map(|_| ()),
            }
            .expect("the mark of another's write");
        }

        /// Tell the ledger the store was put back from an older copy.
        async fn declare_restored(&self) {
            match &self.backing {
                Backing::Memory(store) => store.declare_attention_weighing_restored().await,
                Backing::Sqlite { store, .. } => store.declare_attention_weighing_restored(),
            }
            .expect("the declaration");
        }

        /// A declared restore that raises the ledger's epoch and is cut
        /// before the witness is seated again: the witness refuses.
        async fn declare_restored_and_be_cut(&self) {
            let cut = match &self.backing {
                Backing::Memory(store) => store.declare_attention_weighing_restored().await,
                Backing::Sqlite { store, .. } => store.declare_attention_weighing_restored(),
            };
            assert!(
                matches!(cut, Err(AttentionLedgerError::ContinuityWitness { .. })),
                "{cut:?}"
            );
        }

        /// Create the store's ledger where it has none, as a host's plain
        /// creation does.
        async fn create_ledger(&self) -> AttentionLedgerCreation {
            match &self.backing {
                Backing::Memory(store) => store.ensure_attention_weighing_ledger().await,
                Backing::Sqlite { store, .. } => store
                    .ensure_attention_weighing_ledger()
                    .expect("the creation"),
            }
        }

        /// Take the binding's row out of the ledger.
        async fn remove_row(&self, binding: &WorkAttentionBinding) {
            match &self.backing {
                Backing::Memory(store) => {
                    let key = attention_key(
                        &binding.work_ref.realm_id,
                        &binding.work_ref.namespace,
                        &binding.binding_id,
                    );
                    let removed = store.inner.write().await.attention_weighing.remove(&key);
                    assert!(removed.is_some());
                }
                Backing::Sqlite { .. } => {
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
        }

        /// Take the binding's item out of the store, leaving the binding.
        async fn remove_item(&self, item: &WorkItem) {
            match &self.backing {
                Backing::Memory(store) => {
                    let key = super::super::item_key(&item.realm_id, &item.namespace, &item.id);
                    let removed = store.inner.write().await.items.remove(&key);
                    assert!(removed.is_some());
                }
                Backing::Sqlite { .. } => {
                    let removed = self
                        .raw()
                        .execute(
                            "DELETE FROM workgraph_items WHERE item_id = ?1",
                            rusqlite::params![item.id.as_str()],
                        )
                        .expect("remove the item");
                    assert_eq!(removed, 1);
                }
            }
        }

        /// Everything the store holds that a read could have changed: the
        /// file's bytes (and its write-ahead log's, when it holds any), or
        /// the memory store's bindings, items, ledger rows, receipts and
        /// ledger epoch.
        async fn everything(&self) -> String {
            match &self.backing {
                Backing::Memory(store) => {
                    let guard = store.inner.read().await;
                    format!(
                        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
                        guard.attention_ledger_epoch,
                        guard.attention_weighing,
                        guard.attention_reconciliations,
                        guard.attention,
                        guard.items
                    )
                }
                Backing::Sqlite { dir, .. } => {
                    use sha2::{Digest, Sha256};
                    let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
                    let file = std::fs::read(dir.path().join("workgraph.sqlite")).expect("file");
                    // A read-only connection leaves an empty write-ahead log
                    // beside the file, as every released read of this store
                    // does: a log with nothing in it is no write.
                    let log = std::fs::read(dir.path().join("workgraph.sqlite-wal"))
                        .ok()
                        .filter(|log| !log.is_empty());
                    format!(
                        "file {} bytes sha256 {}; log {:?}",
                        file.len(),
                        digest(&file),
                        log.map(|log| (log.len(), digest(&log)))
                    )
                }
            }
        }

        /// Whether the store has a weighing ledger, asked of the store and
        /// not of the read under test.
        async fn has_ledger(&self) -> bool {
            match &self.backing {
                Backing::Memory(store) => store.inner.read().await.attention_ledger_epoch.is_some(),
                Backing::Sqlite { .. } => meerkat_sqlite::domain_version(
                    &self.raw(),
                    super::super::ATTENTION_WEIGHING_DOMAIN.name,
                )
                .expect("the schema record")
                .is_some(),
            }
        }
    }

    fn claimed_at_ms(item: &WorkItem) -> u64 {
        item.machine_state
            .claimed_at_utc_ms
            .expect("the item is claimed")
    }

    /// A BASELINED BINDING. A binding created into a store with the ledger
    /// is shown with its first record: baselined at the item's revision, no
    /// start, the row written once, carried by the ledger's evidence, and
    /// nothing owed. The item and the binding are answered as before.
    #[tokio::test]
    async fn the_ledger_read_shows_a_baselined_binding() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("baselined").await;
            let status = bench.status(&binding).await;
            assert_eq!(status.item.item, item, "{kind:?}");
            assert_eq!(status.attention, binding, "{kind:?}");
            assert_eq!(
                status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Baselined,
                    starts: 0,
                    item_revision: item.revision,
                    started_claimed_at_utc_ms: 0,
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    started_over_record: AttentionWeighingRecordValue::NoRecord,
                    started_over_item_revision: 0,
                    row_revision: 1,
                    evidence: AttentionLedgerEvidence::Carried,
                    verdict: AttentionWeighingVerdictValue::UpToDate,
                    reconciliations: Vec::new(),
                }),
                "{kind:?}"
            );
        }
    }

    /// A STARTED BINDING. Before the start the reader
    /// is shown positive evidence: a record the ledger carries, no start
    /// yet, and the machine's verdict. After it: the record at "started",
    /// the count, the item revision the start was made at and the claim it
    /// was made under, which is the item's own claim in the same answer.
    #[tokio::test]
    async fn the_ledger_read_shows_a_start_its_count_its_revision_and_its_claim() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (created, binding) = bench.goal("started").await;

            // The item moves, unclaimed: a turn is owed.
            let item = bench.move_item(&created).await;
            assert_eq!(
                bench.view(&binding).await,
                AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Baselined,
                    starts: 0,
                    item_revision: created.revision,
                    started_claimed_at_utc_ms: 0,
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    started_over_record: AttentionWeighingRecordValue::NoRecord,
                    started_over_item_revision: 0,
                    row_revision: 1,
                    evidence: AttentionLedgerEvidence::Carried,
                    verdict: AttentionWeighingVerdictValue::Owed,
                    reconciliations: Vec::new(),
                },
                "{kind:?}"
            );

            // The target claims the item: the record is not bound to that
            // claim yet, and the read does not bind it.
            let item = bench.claim_for(&binding, &item).await;
            assert_eq!(
                bench.view(&binding).await,
                AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Baselined,
                    starts: 0,
                    item_revision: created.revision,
                    started_claimed_at_utc_ms: 0,
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    started_over_record: AttentionWeighingRecordValue::NoRecord,
                    started_over_item_revision: 0,
                    row_revision: 1,
                    evidence: AttentionLedgerEvidence::Carried,
                    verdict: AttentionWeighingVerdictValue::ClaimChanged,
                    reconciliations: Vec::new(),
                },
                "{kind:?}"
            );

            // The start.
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            let row = bench.row(&binding).await.expect("row");
            let status = bench.status(&binding).await;
            assert_eq!(
                status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Started,
                    starts: 1,
                    item_revision: item.revision,
                    started_claimed_at_utc_ms: claimed_at_ms(&status.item.item),
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    started_over_record: AttentionWeighingRecordValue::NoRecord,
                    started_over_item_revision: 0,
                    row_revision: row.row_revision,
                    evidence: AttentionLedgerEvidence::Carried,
                    verdict: AttentionWeighingVerdictValue::Started,
                    reconciliations: Vec::new(),
                }),
                "{kind:?}"
            );
            assert!(row.row_revision > 1, "{kind:?}: the start wrote the row");
            assert_ne!(claimed_at_ms(&status.item.item), 0, "{kind:?}");

            // As the surface answers it: every fact is a member of the
            // answer, and the claim of the start is the item's claim.
            let wire = serde_json::to_value(&status).expect("wire");
            assert_eq!(
                wire["attention_weighing"],
                json!({
                    "ledger": "row",
                    "record": "started",
                    "starts": 1,
                    "item_revision": item.revision,
                    "started_claimed_at_utc_ms": claimed_at_ms(&status.item.item),
                    "incomplete_end_starts": 0,
                    "marked_item_revision": 0,
                    "marked_by": { "writer": "not_marked" },
                    "started_over_record": "no_record",
                    "started_over_item_revision": 0,
                    "row_revision": row.row_revision,
                    "evidence": "carried",
                    "verdict": "started",
                    "reconciliations": [],
                }),
                "{kind:?}"
            );
            assert_eq!(
                wire["attention_weighing"]["started_claimed_at_utc_ms"],
                wire["item"]["machine_state"]["claimed_at_utc_ms"],
                "{kind:?}: the start was made under the claim the item carries"
            );

            // The completion of that start: the record is weighed at the start's
            // revision, the count is kept, and nothing is owed. It is a
            // record value, not the absence of one.
            bench.complete(&binding, &item, 0).await;
            let completed = bench.status(&binding).await;
            let wire = serde_json::to_value(&completed).expect("wire");
            assert_eq!(
                wire["attention_weighing"]["ledger"],
                json!("row"),
                "{kind:?}"
            );
            assert_eq!(
                wire["attention_weighing"]["record"],
                json!("weighed"),
                "{kind:?}"
            );
            assert_eq!(wire["attention_weighing"]["starts"], json!(1), "{kind:?}");
            assert_eq!(
                wire["attention_weighing"]["item_revision"],
                json!(item.revision),
                "{kind:?}"
            );
            assert_eq!(
                wire["attention_weighing"]["verdict"],
                json!("up_to_date"),
                "{kind:?}"
            );
        }
    }

    /// AN UNRESOLVED BINDING. A binding replaced while
    /// its turn was started leaves its row at "started", and its replacement
    /// begins unresolved: the reader is shown the uncertainty as a record
    /// value and as the verdict a start offered to the replacement meets,
    /// which is the decision the store gives that offer.
    #[tokio::test]
    async fn the_ledger_read_shows_an_unresolved_replacement_and_the_start_it_was_left_beside() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, first) = bench.goal("reassigned while started").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&first, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            let started = bench.row(&first).await.expect("row");
            let (replaced, replacement) = bench.reassign(&first).await;

            // The replacement: unresolved, and refused as unresolved.
            let status = bench.status(&replacement).await;
            assert_eq!(
                status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Unresolved,
                    starts: 0,
                    item_revision: 0,
                    started_claimed_at_utc_ms: 0,
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    started_over_record: AttentionWeighingRecordValue::NoRecord,
                    started_over_item_revision: 0,
                    row_revision: 1,
                    evidence: AttentionLedgerEvidence::Carried,
                    verdict: AttentionWeighingVerdictValue::Unresolved,
                    reconciliations: Vec::new(),
                }),
                "{kind:?}"
            );
            assert_eq!(
                bench.offer_start(&replacement, &status.item.item, 0).await,
                AttentionTurnStartDecision::Unresolved,
                "{kind:?}: the refusal the verdict names"
            );
            let wire = serde_json::to_value(&status).expect("wire");
            assert_eq!(
                wire["attention_weighing"]["ledger"],
                json!("row"),
                "{kind:?}"
            );
            assert_eq!(
                wire["attention_weighing"]["record"],
                json!("unresolved"),
                "{kind:?}"
            );
            assert_eq!(
                wire["attention_weighing"]["verdict"],
                json!("unresolved"),
                "{kind:?}"
            );
            assert_eq!(
                wire["attention_weighing"]["evidence"],
                json!("carried"),
                "{kind:?}"
            );

            // The replaced binding: its row is still the start. The machine
            // judges a binding that is not Active no further, and the read
            // says so instead of calling the row trusted or not.
            assert_eq!(
                bench.view(&replaced).await,
                AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Started,
                    starts: 1,
                    item_revision: started.weighing.weighed_item_revision,
                    started_claimed_at_utc_ms: 0,
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    started_over_record: AttentionWeighingRecordValue::NoRecord,
                    started_over_item_revision: 0,
                    row_revision: started.row_revision,
                    evidence: AttentionLedgerEvidence::NotJudged,
                    verdict: AttentionWeighingVerdictValue::NotActive,
                    reconciliations: Vec::new(),
                },
                "{kind:?}"
            );
        }
    }

    /// AN UNTRUSTED ROW. After the store is declared put back from an older
    /// copy the row is of another epoch than the ledger's. The reader is
    /// shown the row as it is stored and told the ledger's evidence does not
    /// carry it; a binding created afterwards is carried.
    #[tokio::test]
    async fn the_ledger_read_shows_a_row_of_another_epoch_as_not_carried() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("an older epoch").await;
            bench.declare_restored().await;
            assert_eq!(
                bench.view(&binding).await,
                AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Baselined,
                    starts: 0,
                    item_revision: item.revision,
                    started_claimed_at_utc_ms: 0,
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    started_over_record: AttentionWeighingRecordValue::NoRecord,
                    started_over_item_revision: 0,
                    row_revision: 1,
                    evidence: AttentionLedgerEvidence::NotCarried,
                    verdict: AttentionWeighingVerdictValue::Untrusted,
                    reconciliations: Vec::new(),
                },
                "{kind:?}"
            );
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Untrusted,
                "{kind:?}: the store's own decision for the same row"
            );
            let (_, fresh) = bench.goal("created after the declaration").await;
            assert!(
                matches!(
                    bench.view(&fresh).await,
                    AttentionWeighingView::Row {
                        evidence: AttentionLedgerEvidence::Carried,
                        ..
                    }
                ),
                "{kind:?}"
            );
        }
    }

    /// NO ROW. A binding whose row is gone is answered "no row": not an
    /// error, not an empty success and not "no ledger".
    #[tokio::test]
    async fn the_ledger_read_answers_no_row_for_a_binding_without_one() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("no row").await;
            bench.remove_row(&binding).await;
            let status = bench.status(&binding).await;
            assert_eq!(status.item.item, item, "{kind:?}");
            assert_eq!(
                status.attention_weighing,
                Some(AttentionWeighingView::NoRow),
                "{kind:?}"
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_weighing"],
                json!({ "ledger": "no_row" }),
                "{kind:?}"
            );
        }
    }

    /// NO LEDGER. A store without the ledger is answered "no ledger", and
    /// the read gives it none.
    #[tokio::test]
    async fn the_ledger_read_answers_no_ledger_and_creates_none() {
        for kind in BOTH {
            let bench = Bench::new(kind, false).await;
            let (_, binding) = bench.goal("no ledger").await;
            let before = bench.everything().await;
            let status = bench.status(&binding).await;
            assert_eq!(
                status.attention_weighing,
                Some(AttentionWeighingView::NoLedger),
                "{kind:?}"
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_weighing"],
                json!({ "ledger": "no_ledger" }),
                "{kind:?}"
            );
            assert!(
                !bench.has_ledger().await,
                "{kind:?}: the read created no ledger"
            );
            assert_eq!(bench.everything().await, before, "{kind:?}");
        }
    }

    /// AN UNREADABLE ROW. A row this binary cannot read as a record is
    /// answered as such. It is never shown as "no row".
    #[tokio::test]
    async fn the_ledger_read_answers_unreadable_for_a_row_it_cannot_read() {
        let bench = Bench::new(Kind::Sqlite, true).await;
        let (_, binding) = bench.goal("unreadable").await;
        bench
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = ?1 WHERE binding_id = ?2",
                rusqlite::params![
                    r#"{"record":"a value this binary does not know"}"#,
                    binding.binding_id.as_str()
                ],
            )
            .expect("write the row");
        assert_eq!(
            bench.view(&binding).await,
            AttentionWeighingView::UnreadableRow
        );
    }

    /// RECONCILIATION RECEIPTS. A record taken out of an attempt nobody
    /// could account for is shown baselined with its count kept, and the
    /// receipt of the act beside it: which attempt, from which value, at
    /// which item revision, by whom and why. Before the act the row names
    /// no receipt; a binding shows its own receipts and no other's.
    #[tokio::test]
    async fn the_ledger_read_shows_the_receipts_of_a_bindings_reconciliations() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, first) = bench.goal("reconciled").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&first, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            let (replaced, replacement) = bench.reassign(&first).await;
            let item = bench.status(&replacement).await.item.item;
            for binding in [&replaced, &replacement] {
                assert!(
                    matches!(
                        bench.view(binding).await,
                        AttentionWeighingView::Row { reconciliations, .. }
                            if reconciliations.is_empty()
                    ),
                    "{kind:?}: no receipt before the act"
                );
            }

            // The replaced binding's started attempt is reconciled.
            bench
                .reconcile(&replaced, &item, 1, "the started turn never completed")
                .await;
            let started_receipt = AttentionReconciliationView {
                item_revision: item.revision,
                starts: 1,
                reconciled_from: AttentionWeighingRecordValue::Started,
                acknowledged_incomplete_end_starts: 0,
                kept_marked_item_revision: 0,
                principal: "operator".to_string(),
                reason: "the started turn never completed".to_string(),
                at: NO_TIME,
            };
            let row = bench.row(&replaced).await.expect("row");
            assert_eq!(
                bench.view(&replaced).await,
                AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Baselined,
                    starts: 1,
                    item_revision: item.revision,
                    started_claimed_at_utc_ms: 0,
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    started_over_record: AttentionWeighingRecordValue::NoRecord,
                    started_over_item_revision: 0,
                    row_revision: row.row_revision,
                    evidence: AttentionLedgerEvidence::NotJudged,
                    verdict: AttentionWeighingVerdictValue::NotActive,
                    reconciliations: vec![started_receipt.clone()],
                },
                "{kind:?}"
            );
            assert!(
                matches!(
                    bench.view(&replacement).await,
                    AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Unresolved,
                        reconciliations,
                        ..
                    } if reconciliations.is_empty()
                ),
                "{kind:?}: the other binding's receipt is not this one's"
            );

            // The replacement's unresolved record is reconciled too.
            bench
                .reconcile(&replacement, &item, 0, "nothing was started for it")
                .await;
            let status = bench.status(&replacement).await;
            let row = bench.row(&replacement).await.expect("row");
            assert_eq!(
                status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Baselined,
                    starts: 0,
                    item_revision: item.revision,
                    started_claimed_at_utc_ms: 0,
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    started_over_record: AttentionWeighingRecordValue::NoRecord,
                    started_over_item_revision: 0,
                    row_revision: row.row_revision,
                    evidence: AttentionLedgerEvidence::Carried,
                    verdict: AttentionWeighingVerdictValue::UpToDate,
                    reconciliations: vec![AttentionReconciliationView {
                        item_revision: item.revision,
                        starts: 0,
                        reconciled_from: AttentionWeighingRecordValue::Unresolved,
                        acknowledged_incomplete_end_starts: 0,
                        kept_marked_item_revision: 0,
                        principal: "operator".to_string(),
                        reason: "nothing was started for it".to_string(),
                        at: NO_TIME,
                    }],
                }),
                "{kind:?}"
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_weighing"]["reconciliations"],
                json!([{
                    "item_revision": item.revision,
                    "starts": 0,
                    "reconciled_from": "unresolved",
                    "acknowledged_incomplete_end_starts": 0,
                    "kept_marked_item_revision": 0,
                    "principal": "operator",
                    "reason": "nothing was started for it",
                    "at": "1970-01-01T00:00:00Z",
                }]),
                "{kind:?}"
            );
            assert!(
                matches!(
                    bench.view(&replaced).await,
                    AttentionWeighingView::Row { reconciliations, .. }
                        if reconciliations == vec![started_receipt.clone()]
                ),
                "{kind:?}: the replaced binding still shows its own receipt only"
            );
        }
    }

    /// CONTINUITY (the fact that closes an automatic start). The reader is
    /// shown the ledger's epoch and its counts of committed starts and
    /// resolutions, the witness's, and the machine's verdict over them. A
    /// witness that knows of a start the ledger does not hold (a state put
    /// back from an older copy reads so) is shown with its own count and
    /// "not carried", which is the decision the store gives an offer then,
    /// while the record's own verdict still says what is owed. The read
    /// asks the witness for its values as stored and never for the reading
    /// that settles its intents. The answer is the store's: a binding that
    /// is not Active is given the same one.
    #[tokio::test]
    async fn the_ledger_read_shows_the_ledger_and_the_witness_and_whether_continuity_is_carried() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let witness = bench.witness.clone().expect("the bench's witness");
            let (item, binding) = bench.goal("carried").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            let settled = witness.settling_readings();

            let status = bench.status(&binding).await;
            assert_eq!(
                status.attention_continuity,
                Some(AttentionContinuityView::Read {
                    ledger_epoch: 1,
                    ledger_starts: 1,
                    ledger_resolutions: 0,
                    enrolled: true,
                    witness: AttentionWitnessView::Held {
                        names_ledger: true,
                        epoch: 1,
                        starts: 1,
                        resolutions: 0,
                    },
                    verdict: AttentionContinuityVerdict::Carried,
                }),
                "{kind:?}"
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_continuity"],
                json!({
                    "continuity": "read",
                    "ledger_epoch": 1,
                    "ledger_starts": 1,
                    "ledger_resolutions": 0,
                    "enrolled": true,
                    "witness": {
                        "witness": "held",
                        "names_ledger": true,
                        "epoch": 1,
                        "starts": 1,
                        "resolutions": 0,
                    },
                    "verdict": "carried",
                }),
                "{kind:?}"
            );

            // The completion is a resolution: both counts follow.
            bench.complete(&binding, &item, 0).await;
            let item = bench.move_item(&item).await;
            let settled_by_the_completion = witness.settling_readings();
            assert!(
                matches!(
                    bench.status(&binding).await.attention_continuity,
                    Some(AttentionContinuityView::Read {
                        ledger_starts: 1,
                        ledger_resolutions: 1,
                        witness: AttentionWitnessView::Held {
                            starts: 1,
                            resolutions: 1,
                            ..
                        },
                        verdict: AttentionContinuityVerdict::Carried,
                        ..
                    })
                ),
                "{kind:?}"
            );

            // The witness knows of a start the ledger does not hold.
            witness.is_ahead_by_a_start();
            let status = bench.status(&binding).await;
            assert_eq!(
                status.attention_continuity,
                Some(AttentionContinuityView::Read {
                    ledger_epoch: 1,
                    ledger_starts: 1,
                    ledger_resolutions: 1,
                    enrolled: true,
                    witness: AttentionWitnessView::Held {
                        names_ledger: true,
                        epoch: 1,
                        starts: 2,
                        resolutions: 1,
                    },
                    verdict: AttentionContinuityVerdict::NotCarried,
                }),
                "{kind:?}"
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_continuity"]["verdict"],
                json!("not_carried"),
                "{kind:?}"
            );
            // The record's own reading is not the witness's: a turn is
            // owed for the item's new revision.
            assert!(
                matches!(
                    status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Weighed,
                        verdict: AttentionWeighingVerdictValue::Owed,
                        evidence: AttentionLedgerEvidence::Carried,
                        ..
                    })
                ),
                "{kind:?}: {:?}",
                status.attention_weighing
            );
            // No read asked the witness for its settling reading.
            assert_eq!(
                witness.settling_readings(),
                settled_by_the_completion.max(settled),
                "{kind:?}: a read settled the witness"
            );
            // The store's own decision for an offer in that state.
            assert_eq!(
                bench.offer_start(&binding, &item, 1).await,
                AttentionTurnStartDecision::ContinuityNotCarried,
                "{kind:?}: the decision the verdict names"
            );

            // Continuity is the store's, not a binding's: a replaced
            // binding and its replacement are given the same answer.
            let (replaced, replacement) = bench.reassign(&binding).await;
            assert_eq!(
                bench.status(&replaced).await.attention_continuity,
                status.attention_continuity,
                "{kind:?}"
            );
            assert_eq!(
                bench.status(&replacement).await.attention_continuity,
                status.attention_continuity,
                "{kind:?}"
            );
        }
    }

    /// NO WITNESS, NO HEAD. A store handle that holds no witness is shown
    /// as such, with a ledger that was created closed (not enrolled), and
    /// continuity is not carried: nothing starts through it. A store with
    /// no ledger has no head to read, and says so.
    #[tokio::test]
    async fn the_ledger_read_shows_a_handle_without_a_witness_and_a_store_without_a_head() {
        for kind in BOTH {
            let bench = Bench::without_a_witness(kind).await;
            let (item, binding) = bench.goal("no witness").await;
            let status = bench.status(&binding).await;
            assert_eq!(
                status.attention_continuity,
                Some(AttentionContinuityView::Read {
                    ledger_epoch: 1,
                    ledger_starts: 0,
                    ledger_resolutions: 0,
                    enrolled: false,
                    witness: AttentionWitnessView::NotHeld,
                    verdict: AttentionContinuityVerdict::NotCarried,
                }),
                "{kind:?}"
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_continuity"]["witness"],
                json!({ "witness": "not_held" }),
                "{kind:?}"
            );
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::ContinuityNotCarried,
                "{kind:?}: the decision the verdict names"
            );

            let bench = Bench::new(kind, false).await;
            let (_, binding) = bench.goal("no ledger").await;
            let status = bench.status(&binding).await;
            assert_eq!(
                status.attention_continuity,
                Some(AttentionContinuityView::NoHead),
                "{kind:?}"
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_continuity"],
                json!({ "continuity": "no_head" }),
                "{kind:?}"
            );
        }
    }

    /// A LEDGER THIS BINARY CANNOT READ. A ledger of a version this binary
    /// does not know and a ledger whose head cannot be read are answers of
    /// their own. Neither is shown as "no ledger", and neither fails the
    /// goal status: the item and the binding are answered as before. A file
    /// that has the ledger's tables and no head row has no ledger, and is
    /// answered so.
    #[tokio::test]
    async fn the_ledger_read_answers_an_unknown_version_and_an_unreadable_head_as_themselves() {
        let bench = Bench::new(Kind::Sqlite, true).await;
        let (item, binding) = bench.goal("a later version").await;
        bench
            .raw()
            .execute(
                "UPDATE meerkat_schema SET version = 99
                  WHERE domain = 'workgraph-attention-weighing'",
                [],
            )
            .expect("stamp a later version");
        let status = bench.status(&binding).await;
        assert_eq!(status.item.item, item);
        assert_eq!(status.attention, binding);
        assert_eq!(
            status.attention_weighing,
            Some(AttentionWeighingView::UnknownLedgerVersion { version: 99 })
        );
        assert_eq!(
            serde_json::to_value(&status).expect("wire")["attention_weighing"],
            json!({ "ledger": "unknown_ledger_version", "version": 99 })
        );

        let bench = Bench::new(Kind::Sqlite, true).await;
        let (item, binding) = bench.goal("an unreadable head").await;
        bench
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing_head SET epoch = -1",
                [],
            )
            .expect("damage the head");
        let status = bench.status(&binding).await;
        assert_eq!(status.item.item, item);
        assert_eq!(
            status.attention_weighing,
            Some(AttentionWeighingView::UnreadableLedger)
        );
        assert_eq!(
            serde_json::to_value(&status).expect("wire")["attention_weighing"],
            json!({ "ledger": "unreadable_ledger" })
        );

        let bench = Bench::new(Kind::Sqlite, true).await;
        let (_, binding) = bench.goal("no head row").await;
        bench
            .raw()
            .execute("DELETE FROM workgraph_attention_weighing_head", [])
            .expect("lose the head");
        assert_eq!(
            bench.view(&binding).await,
            AttentionWeighingView::NoLedger,
            "the ledger's tables without a head row are no ledger"
        );
    }

    /// A STORE THAT DOES NOT OFFER THE READ. The trait's own answer, which
    /// a backend or a wrapper without the read gives, is "unanswered": it is
    /// not an error (the goal status of such a store would fail on it) and
    /// it does not say the store has no ledger.
    #[tokio::test]
    async fn the_ledger_read_of_a_store_without_it_is_unanswered() {
        let (_, binding) = Bench::new(Kind::Memory, true).await.goal("elsewhere").await;
        for turn_starts_enabled in [false, true] {
            let answer = WorkGraphStore::read_attention_weighing(
                &DisabledWorkGraphStore,
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
                turn_starts_enabled,
            )
            .await
            .expect("an answer");
            assert_eq!(answer, AttentionWeighingReading::unanswered());
            assert_eq!(
                serde_json::to_value(&answer.ledger).expect("wire"),
                json!({ "ledger": "unanswered" })
            );
            assert_eq!(
                serde_json::to_value(answer.turn_starts).expect("wire"),
                json!("unanswered")
            );
        }
    }

    /// THE HOST'S SWITCH. Starting
    /// attention turns is opt-in, and a host that has not opted in is shown
    /// as such by the machine's own answer for the binding: `opted_out`,
    /// a member of the answer, with a ledger and without one. Without a
    /// ledger the read still creates none and leaves the store as it was.
    /// With the switch on the machine goes past it, and what the ledger
    /// holds is the same answer either way. A binding that is not Active is
    /// answered before the switch.
    #[tokio::test]
    async fn the_ledger_read_shows_the_host_switch_as_the_machine_answers_it() {
        for kind in BOTH {
            for ledger in [false, true] {
                let bench = Bench::new(kind, ledger).await;
                let (_, binding) = bench.goal("opted out").await;
                let before = bench.everything().await;

                // Through a service the host gave no statement: not opted in.
                let status = bench.status(&binding).await;
                assert_eq!(
                    status.attention_turn_starts,
                    Some(AttentionTurnStarts::OptedOut),
                    "{kind:?} ledger={ledger}"
                );
                let wire = serde_json::to_value(&status).expect("wire");
                assert_eq!(
                    wire["attention_turn_starts"],
                    json!("opted_out"),
                    "{kind:?} ledger={ledger}"
                );
                if ledger {
                    assert_eq!(
                        wire["attention_weighing"]["ledger"],
                        json!("row"),
                        "{kind:?}"
                    );
                } else {
                    assert_eq!(
                        wire["attention_weighing"],
                        json!({ "ledger": "no_ledger" }),
                        "{kind:?}"
                    );
                    assert!(!bench.has_ledger().await, "{kind:?}: no ledger was created");
                }

                // The store's reading under each value of the switch.
                let off = bench.reading(&binding, false).await;
                let on = bench.reading(&binding, true).await;
                assert_eq!(off.turn_starts, AttentionTurnStarts::OptedOut, "{kind:?}");
                assert_eq!(on.turn_starts, AttentionTurnStarts::OptedIn, "{kind:?}");
                assert_eq!(
                    off.ledger, on.ledger,
                    "{kind:?}: the ledger's answer does not depend on the switch"
                );
                assert_eq!(Some(off.ledger), status.attention_weighing, "{kind:?}");

                // The host's statement reaches the machine through the
                // service: a copy whose host said it opted in answers
                // `opted_in` for the same binding.
                assert!(
                    !bench.service.attention_ledger_opt_in().is_opted_in(),
                    "{kind:?}"
                );
                let stated = bench.service.clone().with_attention_ledger_host(
                    crate::AttentionLedgerHost::new(crate::AttentionLedgerOptIn::OptedIn),
                );
                let said = stated
                    .goal_attention_status(GoalStatusRequest {
                        binding_id: binding.binding_id.clone(),
                        realm_id: None,
                        namespace: None,
                    })
                    .await
                    .expect("goal status");
                assert_eq!(
                    said.attention_turn_starts,
                    Some(AttentionTurnStarts::OptedIn),
                    "{kind:?} ledger={ledger}"
                );
                assert_eq!(
                    serde_json::to_value(&said).expect("wire")["attention_turn_starts"],
                    json!("opted_in"),
                    "{kind:?} ledger={ledger}"
                );
                assert_eq!(bench.everything().await, before, "{kind:?} ledger={ledger}");

                // A replaced binding is not Active: answered before the
                // switch, whatever the switch is.
                let (replaced, replacement) = bench.reassign(&binding).await;
                for turn_starts_enabled in [false, true] {
                    assert_eq!(
                        bench
                            .reading(&replaced, turn_starts_enabled)
                            .await
                            .turn_starts,
                        AttentionTurnStarts::NotActive,
                        "{kind:?} ledger={ledger}"
                    );
                }
                assert_eq!(
                    bench.status(&replaced).await.attention_turn_starts,
                    Some(AttentionTurnStarts::NotActive),
                    "{kind:?} ledger={ledger}"
                );
                assert_eq!(
                    bench.reading(&replacement, true).await.turn_starts,
                    AttentionTurnStarts::OptedIn,
                    "{kind:?} ledger={ledger}"
                );
            }
        }
    }

    /// A READ THAT FAILS. The goal status is a released read: when the
    /// ledger's tables cannot be read at all it still answers the item and
    /// the binding, and says of the ledger and of the switch that it has no
    /// answer. It does not fail, and it does not say "no ledger".
    #[tokio::test]
    async fn the_goal_status_answers_without_a_ledger_read_that_failed() {
        let bench = Bench::new(Kind::Sqlite, true).await;
        let (item, binding) = bench.goal("a broken ledger").await;
        bench
            .raw()
            .execute("DROP TABLE workgraph_attention_weighing", [])
            .expect("break the ledger");
        assert!(
            bench
                .store()
                .read_attention_weighing(
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                    false,
                )
                .await
                .is_err(),
            "the store's read fails"
        );
        let status = bench.status(&binding).await;
        assert_eq!(status.item.item, item);
        assert_eq!(status.attention, binding);
        assert_eq!(
            status.attention_weighing,
            Some(AttentionWeighingView::Unanswered)
        );
        assert_eq!(
            status.attention_turn_starts,
            Some(AttentionTurnStarts::Unanswered)
        );
    }

    /// ANNOUNCED, NOT COUNTED YET. The ledger committed a resolution and
    /// its count never reached the witness (the process died between the
    /// two). Until the next act in the store settles it, the witness's
    /// reading that settles nothing names nothing and says why with its
    /// own word. The read shows that word as its own answer, "not settled
    /// yet, ask again", and not as "not carried": nothing is closed, no
    /// restore is owed. The read settles nothing and writes nothing; the
    /// store's next decision counts the resolution, and the read then
    /// says "carried".
    #[tokio::test]
    async fn the_ledger_read_tells_an_announcement_not_counted_yet_from_not_carried() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let witness = bench.witness.clone().expect("the bench's witness");
            let (item, binding) = bench.goal("ended, not yet counted").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            witness.loses_the_next_count();
            bench.complete(&binding, &item, 0).await;
            let settled = witness.settling_readings();
            let before = bench.everything().await;

            for _ in 0..2 {
                let status = bench.status(&binding).await;
                assert_eq!(
                    status.attention_continuity,
                    Some(AttentionContinuityView::Read {
                        ledger_epoch: 1,
                        ledger_starts: 1,
                        ledger_resolutions: 1,
                        enrolled: true,
                        // The witness names nothing for this moment and
                        // carries its own epoch, which is the ledger's.
                        witness: AttentionWitnessView::Held {
                            names_ledger: false,
                            epoch: 1,
                            starts: 0,
                            resolutions: 0,
                        },
                        verdict: AttentionContinuityVerdict::AnnouncementOutstanding,
                    }),
                    "{kind:?}"
                );
                assert_eq!(
                    serde_json::to_value(&status).expect("wire")["attention_continuity"]["verdict"],
                    json!("announcement_outstanding"),
                    "{kind:?}"
                );
                // The record's own reading is not the witness's: the turn
                // that ended weighed the item through its revision.
                assert!(
                    matches!(
                        status.attention_weighing,
                        Some(AttentionWeighingView::Row {
                            record: AttentionWeighingRecordValue::Weighed,
                            verdict: AttentionWeighingVerdictValue::UpToDate,
                            evidence: AttentionLedgerEvidence::Carried,
                            ..
                        })
                    ),
                    "{kind:?}: {:?}",
                    status.attention_weighing
                );
            }
            assert_eq!(
                witness.settling_readings(),
                settled,
                "{kind:?}: a read settled the witness"
            );
            assert_eq!(bench.everything().await, before, "{kind:?}");

            // The store's next decision reads the witness inside its own
            // write: that reading counts the resolution.
            assert_eq!(
                bench.offer_start(&binding, &item, 1).await,
                AttentionTurnStartDecision::UpToDate,
                "{kind:?}"
            );
            assert_eq!(
                bench.status(&binding).await.attention_continuity,
                Some(AttentionContinuityView::Read {
                    ledger_epoch: 1,
                    ledger_starts: 1,
                    ledger_resolutions: 1,
                    enrolled: true,
                    witness: AttentionWitnessView::Held {
                        names_ledger: true,
                        epoch: 1,
                        starts: 1,
                        resolutions: 1,
                    },
                    verdict: AttentionContinuityVerdict::Carried,
                }),
                "{kind:?}"
            );
        }
    }

    /// AN ANNOUNCEMENT OF ANOTHER EPOCH IS NOT "NOT SETTLED YET". The
    /// witness's word is taken only at the ledger's own epoch. A declared
    /// restore that raised the ledger's epoch and was cut before the
    /// witness was seated again leaves a witness of the older epoch that
    /// still says its announcement is outstanding. No settling reading
    /// settles it there, so the read answers "not carried", which is the
    /// truth until a declared restore seats the witness again, and shows
    /// the witness's own epoch beside the ledger's.
    #[tokio::test]
    async fn the_ledger_read_takes_not_settled_yet_only_at_the_ledgers_epoch() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let witness = bench.witness.clone().expect("the bench's witness");
            let (item, binding) = bench.goal("ended, not counted, then a cut restore").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            witness.loses_the_next_count();
            bench.complete(&binding, &item, 0).await;
            assert!(
                matches!(
                    bench.status(&binding).await.attention_continuity,
                    Some(AttentionContinuityView::Read {
                        ledger_epoch: 1,
                        verdict: AttentionContinuityVerdict::AnnouncementOutstanding,
                        ..
                    })
                ),
                "{kind:?}: at the ledger's epoch"
            );

            witness.refuses_the_next_reseat();
            bench.declare_restored_and_be_cut().await;
            let settled = witness.settling_readings();
            let status = bench.status(&binding).await;
            assert_eq!(
                status.attention_continuity,
                Some(AttentionContinuityView::Read {
                    ledger_epoch: 2,
                    ledger_starts: 1,
                    ledger_resolutions: 1,
                    enrolled: true,
                    witness: AttentionWitnessView::Held {
                        names_ledger: false,
                        epoch: 1,
                        starts: 0,
                        resolutions: 0,
                    },
                    verdict: AttentionContinuityVerdict::NotCarried,
                }),
                "{kind:?}"
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_continuity"]["verdict"],
                json!("not_carried"),
                "{kind:?}"
            );
            assert_eq!(
                witness.settling_readings(),
                settled,
                "{kind:?}: a read settled the witness"
            );
            // The store's own decision for an offer in that state.
            assert_eq!(
                bench.offer_start(&binding, &item, 1).await,
                AttentionTurnStartDecision::ContinuityNotCarried,
                "{kind:?}: the decision the verdict names"
            );
        }
    }

    /// A CLOSED LEDGER IS SHOWN WITHOUT ANY ACT. A file that holds rows of
    /// an earlier ledger whose head was lost gets a closed head at the
    /// next creation: a later epoch, no witness enrolled. A host that
    /// opted in beside it is told so by the goal status read itself,
    /// before any decision, attempt ask or resolution is made: not
    /// enrolled, not carried, and the binding's row of the earlier epoch
    /// weighed by nothing. The read creates and settles nothing; the
    /// store's decision for an offer there is the one the verdict names.
    #[tokio::test]
    async fn the_ledger_read_shows_a_closed_ledger_before_any_act() {
        let bench = Bench::new(Kind::Sqlite, true).await;
        let witness = bench.witness.clone().expect("the bench's witness");
        let (item, binding) = bench.goal("its head lost").await;
        let item = bench.move_item(&item).await;
        assert_eq!(
            bench.offer_start(&binding, &item, 0).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        bench
            .raw()
            .execute("DELETE FROM workgraph_attention_weighing_head", [])
            .expect("the head removed");
        assert!(
            matches!(
                bench.create_ledger().await,
                AttentionLedgerCreation::CreatedClosed { .. }
            ),
            "a head made over an earlier ledger's rows is closed"
        );
        let settled = witness.settling_readings();
        let before = bench.everything().await;

        for _ in 0..2 {
            let status = bench.status(&binding).await;
            assert!(
                matches!(
                    status.attention_continuity,
                    Some(AttentionContinuityView::Read {
                        ledger_epoch: 2,
                        enrolled: false,
                        witness: AttentionWitnessView::Held {
                            names_ledger: false,
                            ..
                        },
                        verdict: AttentionContinuityVerdict::NotCarried,
                        ..
                    })
                ),
                "{:?}",
                status.attention_continuity
            );
            let wire = serde_json::to_value(&status).expect("wire");
            assert_eq!(wire["attention_continuity"]["enrolled"], json!(false));
            assert_eq!(
                wire["attention_continuity"]["verdict"],
                json!("not_carried")
            );
            // The binding's row is of the earlier epoch: the ledger's
            // evidence does not carry it.
            assert!(
                matches!(
                    status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Started,
                        starts: 1,
                        evidence: AttentionLedgerEvidence::NotCarried,
                        verdict: AttentionWeighingVerdictValue::Untrusted,
                        ..
                    })
                ),
                "{:?}",
                status.attention_weighing
            );
        }
        assert_eq!(
            witness.settling_readings(),
            settled,
            "a read settled the witness"
        );
        assert_eq!(bench.everything().await, before, "the reads wrote");

        // The first act there is refused as the read said it would be.
        assert_eq!(
            bench.offer_start(&binding, &item, 1).await,
            AttentionTurnStartDecision::ContinuityNotCarried
        );
    }

    /// A START THAT ENDED INCOMPLETE. The run of a started turn ended
    /// without completing after a request was staged: what it did is not
    /// known. The read shows the record's own state for it, the start's
    /// count and revision kept, and the marker of unknown effects. While
    /// no write by another is marked past the started revision the
    /// machine's verdict is `ended_incomplete`, whether or not the item
    /// has moved: the item of the same answer carries its revision now, so
    /// "moved since, writer not known" is two members of one answer and a
    /// marked revision of 0, with nothing inferred. A marked write by
    /// another reads `owed`; the one later start and its completion keep
    /// the marker. The read writes nothing.
    #[tokio::test]
    async fn the_ledger_read_shows_a_start_that_ended_incomplete_and_what_is_known_since() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("a run that ended incomplete").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            bench.end_incomplete(&binding, &item, 0).await;

            // Ended, and the item stands at the started revision.
            let status = bench.status(&binding).await;
            assert_eq!(status.item.item.revision, item.revision, "{kind:?}");
            assert!(
                matches!(
                    status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::EndedIncomplete,
                        starts: 1,
                        item_revision,
                        incomplete_end_starts: 1,
                        marked_item_revision: 0,
                        evidence: AttentionLedgerEvidence::Carried,
                        verdict: AttentionWeighingVerdictValue::EndedIncomplete,
                        ..
                    }) if item_revision == item.revision
                ),
                "{kind:?}: {:?}",
                status.attention_weighing
            );
            let wire = serde_json::to_value(&status).expect("wire");
            assert_eq!(
                wire["attention_weighing"]["record"],
                json!("ended_incomplete"),
                "{kind:?}"
            );
            assert_eq!(
                wire["attention_weighing"]["verdict"],
                json!("ended_incomplete"),
                "{kind:?}"
            );
            assert_eq!(
                wire["attention_weighing"]["incomplete_end_starts"],
                json!(1),
                "{kind:?}"
            );
            assert_eq!(
                wire["attention_weighing"]["marked_item_revision"],
                json!(0),
                "{kind:?}"
            );
            assert_eq!(
                status.attention_turn_starts,
                Some(AttentionTurnStarts::OptedOut),
                "{kind:?}: this line's service hands the switch off"
            );
            assert_eq!(
                bench.reading(&binding, true).await.turn_starts,
                AttentionTurnStarts::OptedIn,
                "{kind:?}: the ended verdict is given past the host's switch"
            );

            // The item moves and nobody says whose write it was: the same
            // verdict, no marked revision, and the item of the same answer
            // past the started revision.
            let moved = bench.move_item(&item).await;
            let before = bench.everything().await;
            for _ in 0..2 {
                let status = bench.status(&binding).await;
                assert!(status.item.item.revision > item.revision, "{kind:?}");
                assert!(
                    matches!(
                        status.attention_weighing,
                        Some(AttentionWeighingView::Row {
                            record: AttentionWeighingRecordValue::EndedIncomplete,
                            starts: 1,
                            item_revision,
                            incomplete_end_starts: 1,
                            marked_item_revision: 0,
                            verdict: AttentionWeighingVerdictValue::EndedIncomplete,
                            ..
                        }) if item_revision == item.revision
                    ),
                    "{kind:?}: {:?}",
                    status.attention_weighing
                );
            }
            assert_eq!(
                bench.everything().await,
                before,
                "{kind:?}: the reads wrote"
            );
            assert_eq!(
                bench.offer_start(&binding, &moved, 1).await,
                AttentionTurnStartDecision::EndedIncomplete,
                "{kind:?}: the decision the verdict names"
            );

            // A write by another is marked: one turn is owed.
            bench
                .mark_anothers_write(&binding, AttentionWriter::Member(another_member()))
                .await;
            let status = bench.status(&binding).await;
            assert!(
                matches!(
                    &status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::EndedIncomplete,
                        starts: 1,
                        item_revision,
                        incomplete_end_starts: 1,
                        marked_item_revision,
                        marked_by: AttentionMarkedByView::Member { owner },
                        verdict: AttentionWeighingVerdictValue::Owed,
                        ..
                    }) if *item_revision == item.revision
                        && *marked_item_revision == moved.revision
                        && *owner == another_member()
                ),
                "{kind:?}: {:?}",
                status.attention_weighing
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_weighing"]["marked_by"],
                json!({
                    "writer": "member",
                    "owner": { "kind": "agent", "id": "another-member" },
                }),
                "{kind:?}"
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_weighing"]["marked_item_revision"],
                json!(moved.revision),
                "{kind:?}"
            );

            // The one later start, under the next count. It is made for
            // the marked write while the marker stands: the mark and its
            // writer stay until it completes, so the outstanding start
            // shows whose write it was made for, and the record says what
            // it was made over.
            assert_eq!(
                bench.offer_start(&binding, &moved, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{kind:?}"
            );
            let view = bench.view(&binding).await;
            assert!(
                matches!(
                    &view,
                    AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Started,
                        starts: 2,
                        item_revision,
                        incomplete_end_starts: 1,
                        marked_item_revision,
                        marked_by: AttentionMarkedByView::Member { owner },
                        started_over_record: AttentionWeighingRecordValue::EndedIncomplete,
                        started_over_item_revision,
                        verdict: AttentionWeighingVerdictValue::Started,
                        ..
                    } if *item_revision == moved.revision
                        && *marked_item_revision == moved.revision
                        && *owner == another_member()
                        && *started_over_item_revision == item.revision
                ),
                "{kind:?}: {view:?}"
            );
            // Its completion: the mark is spent, the marker stays.
            bench.complete(&binding, &moved, 1).await;
            let view = bench.view(&binding).await;
            assert!(
                matches!(
                    &view,
                    AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Weighed,
                        starts: 2,
                        incomplete_end_starts: 1,
                        marked_item_revision: 0,
                        marked_by: AttentionMarkedByView::NotMarked,
                        started_over_record: AttentionWeighingRecordValue::NoRecord,
                        started_over_item_revision: 0,
                        verdict: AttentionWeighingVerdictValue::UpToDate,
                        ..
                    }
                ),
                "{kind:?}: the marker stands beside a weighed record: {view:?}"
            );
        }
    }

    /// AN ACKNOWLEDGMENT THAT KEPT A NAMED MARK SAYS SO ON ITS RECEIPT. A
    /// write by a named writer is marked past the ended start, and the
    /// operator then acknowledges the incomplete end. That write was owed
    /// before the acknowledgment and is owed after it: the record is left
    /// baselined at the ended start's revision, with the mark and without
    /// the marker, and one turn is owed. The receipt carries the revision
    /// the actor fenced the act by, which is NOT where the record was
    /// left, and says which marked write the act kept owed. That member
    /// is the machine's word for the act: it reads the same after the owed
    /// turn started and the row's mark is spent.
    #[tokio::test]
    async fn the_ledger_read_shows_the_marked_write_an_acknowledgment_kept_owed() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("ended, marked, then acknowledged").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            bench.end_incomplete(&binding, &item, 0).await;
            let moved = bench.move_item(&item).await;
            bench
                .mark_anothers_write(&binding, AttentionWriter::Member(another_member()))
                .await;
            bench
                .acknowledge_incomplete_end(&binding, &moved, 1, "seen by the operator")
                .await;

            let kept = AttentionReconciliationView {
                item_revision: moved.revision,
                starts: 1,
                reconciled_from: AttentionWeighingRecordValue::EndedIncomplete,
                acknowledged_incomplete_end_starts: 1,
                kept_marked_item_revision: moved.revision,
                principal: "operator".to_string(),
                reason: "seen by the operator".to_string(),
                at: NO_TIME,
            };
            let status = bench.status(&binding).await;
            assert!(
                matches!(
                    &status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Baselined,
                        starts: 1,
                        item_revision,
                        incomplete_end_starts: 0,
                        marked_item_revision,
                        marked_by: AttentionMarkedByView::Member { owner },
                        verdict: AttentionWeighingVerdictValue::Owed,
                        reconciliations,
                        ..
                    }) if *item_revision == item.revision
                        && *marked_item_revision == moved.revision
                        && *owner == another_member()
                        && *reconciliations == vec![kept.clone()]
                ),
                "{kind:?}: {:?}",
                status.attention_weighing
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_weighing"]["reconciliations"]
                    [0]["kept_marked_item_revision"],
                json!(moved.revision),
                "{kind:?}"
            );

            // The owed turn starts and spends the row's mark; the receipt
            // still says what the acknowledgment kept.
            assert_eq!(
                bench.offer_start(&binding, &moved, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{kind:?}"
            );
            let view = bench.view(&binding).await;
            assert!(
                matches!(
                    &view,
                    AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Started,
                        starts: 2,
                        marked_item_revision: 0,
                        marked_by: AttentionMarkedByView::NotMarked,
                        reconciliations,
                        ..
                    } if *reconciliations == vec![kept.clone()]
                ),
                "{kind:?}: {view:?}"
            );
        }
    }

    /// A RECEIPT SAYS WHEN ITS ACT WAS MADE. The receipt of a
    /// reconciliation keeps the store's clock reading for the act, and the
    /// read shows it: it lies between two clock readings taken around the
    /// act, a second read gives the same instant, and on the wire it is an
    /// RFC 3339 time that names that instant.
    #[tokio::test]
    async fn the_ledger_read_shows_when_a_reconciliation_was_made() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("reconciled at a time").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            let before = Utc::now();
            bench
                .reconcile(&binding, &item, 1, "the started turn never completed")
                .await;
            let after = Utc::now();

            let status = bench.status_as_read(&binding).await;
            let reconciliations = match &status.attention_weighing {
                Some(AttentionWeighingView::Row {
                    reconciliations, ..
                }) => reconciliations.clone(),
                _ => Vec::new(),
            };
            assert_eq!(
                reconciliations.len(),
                1,
                "{kind:?}: {:?}",
                status.attention_weighing
            );
            let at = reconciliations[0].at;
            assert!(
                before <= at && at <= after,
                "{kind:?}: {before} <= {at} <= {after}"
            );
            let again = bench.status_as_read(&binding).await;
            assert_eq!(
                again.attention_weighing, status.attention_weighing,
                "{kind:?}: a second read gives the same receipt"
            );
            let wire = serde_json::to_value(&status).expect("wire");
            let on_the_wire = wire["attention_weighing"]["reconciliations"][0]["at"]
                .as_str()
                .expect("a time on the wire");
            assert_eq!(
                DateTime::parse_from_rfc3339(on_the_wire)
                    .expect("an RFC 3339 time")
                    .with_timezone(&Utc),
                at,
                "{kind:?}"
            );
        }
    }

    /// THE MARKER IS CLEARED ONLY BY THE ACT THAT SAYS SO. An ordinary
    /// reconciliation of an ended record leaves it baselined and keeps the
    /// marker of unknown effects; its receipt acknowledges nothing. Only
    /// the act that says it acknowledges the incomplete end, and names
    /// that start's count, clears the marker, and its receipt says which
    /// start was acknowledged and by whom. The receipt never says what the
    /// run did. On a record that still stands ended, the acknowledging act
    /// also baselines it.
    #[tokio::test]
    async fn the_ledger_read_keeps_the_marker_of_unknown_effects_until_it_is_acknowledged() {
        for kind in BOTH {
            // The ordinary reconciliation first, the acknowledgment after.
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("ended, baselined, then acknowledged").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            bench.end_incomplete(&binding, &item, 0).await;
            bench
                .reconcile(&binding, &item, 1, "the operator baselines it")
                .await;
            let baselined_receipt = AttentionReconciliationView {
                item_revision: item.revision,
                starts: 1,
                reconciled_from: AttentionWeighingRecordValue::EndedIncomplete,
                acknowledged_incomplete_end_starts: 0,
                kept_marked_item_revision: 0,
                principal: "operator".to_string(),
                reason: "the operator baselines it".to_string(),
                at: NO_TIME,
            };
            let view = bench.view(&binding).await;
            assert!(
                matches!(
                    &view,
                    AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Baselined,
                        starts: 1,
                        incomplete_end_starts: 1,
                        marked_item_revision: 0,
                        verdict: AttentionWeighingVerdictValue::UpToDate,
                        reconciliations,
                        ..
                    } if *reconciliations == vec![baselined_receipt.clone()]
                ),
                "{kind:?}: {view:?}"
            );

            bench
                .acknowledge_incomplete_end(&binding, &item, 1, "seen by the operator")
                .await;
            let status = bench.status(&binding).await;
            assert!(
                matches!(
                    &status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Baselined,
                        starts: 1,
                        incomplete_end_starts: 0,
                        reconciliations,
                        ..
                    }) if *reconciliations == vec![
                        baselined_receipt.clone(),
                        AttentionReconciliationView {
                            item_revision: item.revision,
                            starts: 1,
                            reconciled_from: AttentionWeighingRecordValue::Baselined,
                            acknowledged_incomplete_end_starts: 1,
                            kept_marked_item_revision: 0,
                            principal: "operator".to_string(),
                            reason: "seen by the operator".to_string(),
                            at: NO_TIME,
                        },
                    ]
                ),
                "{kind:?}: {:?}",
                status.attention_weighing
            );
            assert_eq!(
                serde_json::to_value(&status).expect("wire")["attention_weighing"]["reconciliations"]
                    [1],
                json!({
                    "item_revision": item.revision,
                    "starts": 1,
                    "reconciled_from": "baselined",
                    "acknowledged_incomplete_end_starts": 1,
                    "kept_marked_item_revision": 0,
                    "principal": "operator",
                    "reason": "seen by the operator",
                    "at": "1970-01-01T00:00:00Z",
                }),
                "{kind:?}"
            );

            // The acknowledgment of a record that still stands ended.
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("ended, then acknowledged").await;
            let item = bench.move_item(&item).await;
            assert_eq!(
                bench.offer_start(&binding, &item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            bench.end_incomplete(&binding, &item, 0).await;
            bench
                .acknowledge_incomplete_end(&binding, &item, 1, "seen by the operator")
                .await;
            let view = bench.view(&binding).await;
            assert!(
                matches!(
                    &view,
                    AttentionWeighingView::Row {
                        record: AttentionWeighingRecordValue::Baselined,
                        starts: 1,
                        incomplete_end_starts: 0,
                        marked_item_revision: 0,
                        reconciliations,
                        ..
                    } if *reconciliations == vec![AttentionReconciliationView {
                        item_revision: item.revision,
                        starts: 1,
                        reconciled_from: AttentionWeighingRecordValue::EndedIncomplete,
                        acknowledged_incomplete_end_starts: 1,
                        kept_marked_item_revision: 0,
                        principal: "operator".to_string(),
                        reason: "seen by the operator".to_string(),
                        at: NO_TIME,
                    }]
                ),
                "{kind:?}: {view:?}"
            );
        }
    }

    /// THE LIST OF UNACKNOWLEDGED INCOMPLETE ENDS. An operator finds every
    /// record of a realm and namespace that still carries the marker of an
    /// incomplete end without knowing a binding: the record is listed
    /// while it stands ended, and stays listed with its value of the
    /// moment after a later start, its completion and an ordinary
    /// reconciliation moved it on. Only the acknowledging act takes it out
    /// of the list. A record that never ended incomplete is not listed,
    /// nor is another namespace's. The list is one read and writes
    /// nothing.
    #[tokio::test]
    async fn the_list_of_incomplete_ends_names_a_record_until_it_is_acknowledged() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            assert_eq!(
                bench.incomplete_ends().await,
                AttentionIncompleteEndsView::Read {
                    ledger_epoch: 1,
                    records: Vec::new(),
                    unreadable_rows: Vec::new(),
                },
                "{kind:?}: nothing ended yet"
            );

            // One start completes as it should; two end incomplete.
            let (plain_item, plain) = bench.goal("completed as it should").await;
            let plain_item = bench.move_item(&plain_item).await;
            assert_eq!(
                bench.offer_start(&plain, &plain_item, 0).await,
                AttentionTurnStartDecision::Started { starts: 1 },
                "{kind:?}"
            );
            bench.complete(&plain, &plain_item, 0).await;
            let mut ended = Vec::new();
            for title in ["ended, then moved on by a start", "ended, then baselined"] {
                let (item, binding) = bench.goal(title).await;
                let item = bench.move_item(&item).await;
                assert_eq!(
                    bench.offer_start(&binding, &item, 0).await,
                    AttentionTurnStartDecision::Started { starts: 1 },
                    "{kind:?}"
                );
                bench.end_incomplete(&binding, &item, 0).await;
                ended.push((item, binding));
            }
            let listed = |binding: &WorkAttentionBinding,
                          item: &WorkItem,
                          record: AttentionWeighingRecordValue,
                          starts: u64,
                          marked_item_revision: u64| {
                AttentionIncompleteEndRecordView {
                    binding_id: binding.binding_id.clone(),
                    item_id: item.id.clone(),
                    record,
                    starts,
                    item_revision: item.revision,
                    incomplete_end_starts: 1,
                    marked_item_revision,
                    marked_by: AttentionMarkedByView::NotMarked,
                    record_epoch: 1,
                }
            };
            let in_order = |mut records: Vec<AttentionIncompleteEndRecordView>| {
                records.sort_by(|a, b| a.binding_id.cmp(&b.binding_id));
                AttentionIncompleteEndsView::Read {
                    ledger_epoch: 1,
                    records,
                    unreadable_rows: Vec::new(),
                }
            };
            let (first_item, first) = ended[0].clone();
            let (second_item, second) = ended[1].clone();
            let before = bench.everything().await;
            let both_ended = in_order(vec![
                listed(
                    &first,
                    &first_item,
                    AttentionWeighingRecordValue::EndedIncomplete,
                    1,
                    0,
                ),
                listed(
                    &second,
                    &second_item,
                    AttentionWeighingRecordValue::EndedIncomplete,
                    1,
                    0,
                ),
            ]);
            assert_eq!(bench.incomplete_ends().await, both_ended, "{kind:?}");
            assert_eq!(bench.incomplete_ends().await, both_ended, "{kind:?}");
            assert_eq!(bench.everything().await, before, "{kind:?}: the list wrote");

            // Another namespace of the same store lists none of them.
            assert_eq!(
                bench
                    .store()
                    .read_attention_incomplete_ends(
                        &first.work_ref.realm_id,
                        &WorkNamespace::new("another").expect("a namespace"),
                    )
                    .await
                    .expect("the list"),
                AttentionIncompleteEndsView::Read {
                    ledger_epoch: 1,
                    records: Vec::new(),
                    unreadable_rows: Vec::new(),
                },
                "{kind:?}"
            );

            // The first moves on by another's marked write, the one later
            // start and its completion; the second by an ordinary
            // reconciliation. Both still carry the marker and are listed
            // with what their record says now.
            let first_moved = bench.move_item(&first_item).await;
            bench
                .mark_anothers_write(
                    &first,
                    AttentionWriter::HostOperator {
                        principal: "operator-b".to_string(),
                    },
                )
                .await;
            let marked = bench.incomplete_ends().await;
            assert!(
                matches!(
                    &marked,
                    AttentionIncompleteEndsView::Read { records, .. }
                        if records.iter().any(|record| {
                            record.binding_id == first.binding_id
                                && record.marked_item_revision == first_moved.revision
                                && record.marked_by
                                    == AttentionMarkedByView::HostOperator {
                                        principal: "operator-b".to_string(),
                                    }
                        })
                ),
                "{kind:?}: {marked:?}"
            );
            assert_eq!(
                serde_json::to_value(bench.view(&first).await).expect("wire")["marked_by"],
                json!({ "writer": "host_operator", "principal": "operator-b" }),
                "{kind:?}"
            );
            assert_eq!(
                bench.offer_start(&first, &first_moved, 1).await,
                AttentionTurnStartDecision::Started { starts: 2 },
                "{kind:?}"
            );
            bench.complete(&first, &first_moved, 1).await;
            bench
                .reconcile(&second, &second_item, 1, "the operator baselines it")
                .await;
            let moved_on = in_order(vec![
                listed(
                    &first,
                    &first_moved,
                    AttentionWeighingRecordValue::Weighed,
                    2,
                    0,
                ),
                listed(
                    &second,
                    &second_item,
                    AttentionWeighingRecordValue::Baselined,
                    1,
                    0,
                ),
            ]);
            let answer = bench.incomplete_ends().await;
            assert_eq!(answer, moved_on, "{kind:?}");
            let wire = serde_json::to_value(&answer).expect("wire");
            assert_eq!(wire["ledger"], json!("read"), "{kind:?}");
            assert_eq!(wire["ledger_epoch"], json!(1), "{kind:?}");
            assert_eq!(wire["unreadable_rows"], json!([]), "{kind:?}");
            let first_on_the_wire = wire["records"]
                .as_array()
                .expect("records")
                .iter()
                .find(|record| record["binding_id"] == json!(first.binding_id.as_str()))
                .expect("the first record");
            assert_eq!(
                *first_on_the_wire,
                json!({
                    "binding_id": first.binding_id.as_str(),
                    "item_id": first_item.id.as_str(),
                    "record": "weighed",
                    "starts": 2,
                    "item_revision": first_moved.revision,
                    "incomplete_end_starts": 1,
                    "marked_item_revision": 0,
                    "marked_by": { "writer": "not_marked" },
                    "record_epoch": 1,
                }),
                "{kind:?}"
            );

            // Only the acknowledging act takes a record out of the list.
            bench
                .acknowledge_incomplete_end(&second, &second_item, 1, "seen by the operator")
                .await;
            assert_eq!(
                bench.incomplete_ends().await,
                in_order(vec![listed(
                    &first,
                    &first_moved,
                    AttentionWeighingRecordValue::Weighed,
                    2,
                    0,
                )]),
                "{kind:?}"
            );
            bench
                .acknowledge_incomplete_end(&first, &first_moved, 1, "seen by the operator")
                .await;
            assert_eq!(
                bench.incomplete_ends().await,
                in_order(Vec::new()),
                "{kind:?}: every end is acknowledged"
            );
        }
    }

    /// A LEDGER OF AN EARLIER VERSION, AND THE SAME FILE MIGRATED. Over a
    /// copy of a real version 1 file: before a host's start migrated it,
    /// the goal status read and the list say that the ledger is of an
    /// earlier version, which is neither "no ledger" nor a version this
    /// binary does not know, and they leave the file byte for byte what
    /// it was. Once a host's creation call migrated it, the receipt the
    /// earlier build wrote reads with nothing acknowledged, the row with
    /// no marker, no mark and no writer, and the list reads its rows.
    #[tokio::test]
    async fn the_ledger_read_says_an_earlier_version_and_reads_the_migrated_file() {
        let bench = Bench::over_the_version_1_file();
        let reconciled = GoalStatusRequest {
            binding_id: crate::WorkAttentionBindingId::new(RECONCILED_IN_THE_VERSION_1_FILE)
                .expect("a binding id"),
            realm_id: None,
            namespace: None,
        };
        let before = bench.everything().await;
        let status = bench
            .service
            .goal_attention_status(reconciled.clone())
            .await
            .expect("goal status");
        assert_eq!(
            status.attention_weighing,
            Some(AttentionWeighingView::EarlierLedgerVersion { version: 1 })
        );
        assert_eq!(
            serde_json::to_value(&status).expect("wire")["attention_weighing"],
            json!({ "ledger": "earlier_ledger_version", "version": 1 })
        );
        assert_eq!(
            status.attention_continuity,
            Some(AttentionContinuityView::NoHead)
        );
        let list = bench.incomplete_ends().await;
        assert_eq!(
            list,
            AttentionIncompleteEndsView::EarlierLedgerVersion { version: 1 }
        );
        assert_eq!(
            serde_json::to_value(&list).expect("wire"),
            json!({ "ledger": "earlier_ledger_version", "version": 1 })
        );
        assert_eq!(bench.everything().await, before, "the reads wrote");

        // A host's creation call migrates the file; the reads then read it.
        bench.create_ledger().await;
        let version: i64 = bench
            .raw()
            .query_row(
                "SELECT version FROM meerkat_schema
                  WHERE domain = 'workgraph-attention-weighing'",
                [],
                |row| row.get(0),
            )
            .expect("the ledger's version");
        assert_eq!(version, 3);
        let status = bench
            .service
            .goal_attention_status(reconciled)
            .await
            .expect("goal status");
        assert!(
            matches!(
                &status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    incomplete_end_starts: 0,
                    marked_item_revision: 0,
                    marked_by: AttentionMarkedByView::NotMarked,
                    reconciliations,
                    ..
                }) if reconciliations.len() == 1
                    && reconciliations[0].acknowledged_incomplete_end_starts == 0
                    // The earlier build wrote the receipt's time, and it
                    // reads as written.
                    && reconciliations[0].at != NO_TIME
                    && reconciliations[0].at < Utc::now()
            ),
            "{:?}",
            status.attention_weighing
        );
        let list = bench.incomplete_ends().await;
        assert!(
            matches!(
                &list,
                AttentionIncompleteEndsView::Read { records, unreadable_rows, .. }
                    if records.is_empty() && unreadable_rows.is_empty()
            ),
            "{list:?}"
        );
    }

    /// THE LIST SAYS WHAT IT COULD NOT READ. A store without a ledger, a
    /// ledger of a version this binary does not know and a ledger whose
    /// head cannot be read are answers of their own, never an empty list.
    /// A row this binary cannot read is named beside the records: whether
    /// it carries the marker is not known, so it is neither listed nor
    /// passed over. A store that does not offer the read answers
    /// "unanswered", and a grant of another realm is refused as every list
    /// read of the service refuses it.
    #[tokio::test]
    async fn the_list_of_incomplete_ends_says_what_it_could_not_read() {
        for kind in BOTH {
            assert_eq!(
                Bench::new(kind, false).await.incomplete_ends().await,
                AttentionIncompleteEndsView::NoLedger,
                "{kind:?}"
            );
            let bench = Bench::new(kind, true).await;
            let refused = bench
                .service_of_another_realm()
                .attention_incomplete_ends(Some("realm".to_string()), None)
                .await
                .expect_err("the grant does not reach our realm");
            assert!(
                matches!(refused, WorkGraphError::InvalidInput(_)),
                "{kind:?}: {refused:?}"
            );
        }
        let unanswered = WorkGraphStore::read_attention_incomplete_ends(
            &DisabledWorkGraphStore,
            "realm",
            &WorkNamespace::default(),
        )
        .await
        .expect("an answer");
        assert_eq!(unanswered, AttentionIncompleteEndsView::Unanswered);
        assert_eq!(
            serde_json::to_value(&unanswered).expect("wire"),
            json!({ "ledger": "unanswered" })
        );

        // A row that cannot be read, beside one that ended incomplete.
        let bench = Bench::new(Kind::Sqlite, true).await;
        let (item, ended) = bench.goal("ended").await;
        let item = bench.move_item(&item).await;
        assert_eq!(
            bench.offer_start(&ended, &item, 0).await,
            AttentionTurnStartDecision::Started { starts: 1 }
        );
        bench.end_incomplete(&ended, &item, 0).await;
        let (_, unreadable) = bench.goal("unreadable").await;
        bench
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing SET weighing_json = ?1 WHERE binding_id = ?2",
                rusqlite::params![
                    r#"{"record":"a value this binary does not know"}"#,
                    unreadable.binding_id.as_str()
                ],
            )
            .expect("write the row");
        let answer = bench.incomplete_ends().await;
        assert!(
            matches!(
                &answer,
                AttentionIncompleteEndsView::Read { records, unreadable_rows, .. }
                    if records.len() == 1
                        && records[0].binding_id == ended.binding_id
                        && *unreadable_rows == vec![unreadable.binding_id.as_str().to_string()]
            ),
            "{answer:?}"
        );

        // A ledger this binary cannot read.
        bench
            .raw()
            .execute(
                "UPDATE meerkat_schema SET version = 99
                  WHERE domain = 'workgraph-attention-weighing'",
                [],
            )
            .expect("stamp a later version");
        let answer = bench.incomplete_ends().await;
        assert_eq!(
            answer,
            AttentionIncompleteEndsView::UnknownLedgerVersion { version: 99 }
        );
        assert_eq!(
            serde_json::to_value(&answer).expect("wire"),
            json!({ "ledger": "unknown_ledger_version", "version": 99 })
        );
        let bench = Bench::new(Kind::Sqlite, true).await;
        bench
            .raw()
            .execute(
                "UPDATE workgraph_attention_weighing_head SET epoch = -1",
                [],
            )
            .expect("damage the head");
        assert_eq!(
            bench.incomplete_ends().await,
            AttentionIncompleteEndsView::UnreadableLedger
        );
    }

    /// THE READ WRITES NOTHING. With a live claim the record is not bound
    /// to, a decision would bind the record before it answers. The read
    /// answers the same verdict again and again and the store is, byte for
    /// byte, what it was: no bind, no row revision, no ledger write.
    #[tokio::test]
    async fn the_ledger_read_writes_nothing() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("read only").await;
            let item = bench.move_item(&item).await;
            bench.claim_for(&binding, &item).await;
            let row = bench.row(&binding).await;
            let before = bench.everything().await;
            for _ in 0..3 {
                assert!(
                    matches!(
                        bench.view(&binding).await,
                        AttentionWeighingView::Row {
                            verdict: AttentionWeighingVerdictValue::ClaimChanged,
                            row_revision: 1,
                            ..
                        }
                    ),
                    "{kind:?}"
                );
            }
            assert_eq!(bench.row(&binding).await, row, "{kind:?}");
            assert_eq!(bench.everything().await, before, "{kind:?}");
        }
    }

    /// AUTHORIZATION. The ledger is read behind the binding read and the
    /// item read, with their refusals and no other: a service whose grant
    /// is another realm's is refused as its binding read refuses it, and a
    /// binding whose item cannot be read is refused as the item read
    /// refuses it. Neither is told anything of the ledger.
    #[tokio::test]
    async fn the_ledger_read_is_refused_as_the_binding_and_item_reads_are() {
        for kind in BOTH {
            let bench = Bench::new(kind, true).await;
            let (item, binding) = bench.goal("authorized").await;
            assert!(bench.status(&binding).await.attention_weighing.is_some());

            // Another realm's grant, asking in its own scope and in ours.
            let elsewhere = bench.service_of_another_realm();
            let own_scope = elsewhere
                .goal_attention_status(GoalStatusRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect_err("another realm's grant reads no binding of ours");
            assert!(
                matches!(own_scope, WorkGraphError::AttentionNotFound { .. }),
                "{kind:?}: {own_scope:?}"
            );
            let our_scope = elsewhere
                .goal_attention_status(GoalStatusRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: Some("realm".to_string()),
                    namespace: None,
                })
                .await
                .expect_err("the grant does not reach our realm");
            let item_read = elsewhere
                .get(Some("realm".to_string()), None, item.id.clone())
                .await
                .expect_err("the grant does not reach our realm");
            assert!(
                matches!(our_scope, WorkGraphError::InvalidInput(_)),
                "{kind:?}: {our_scope:?}"
            );
            assert_eq!(our_scope.to_string(), item_read.to_string(), "{kind:?}");

            // The binding without its item: the item read's own refusal.
            bench.remove_item(&item).await;
            let refused = bench
                .service
                .goal_attention_status(GoalStatusRequest {
                    binding_id: binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect_err("no item, no answer");
            let item_read = bench
                .service
                .get(None, None, item.id.clone())
                .await
                .expect_err("the item is gone");
            assert!(
                matches!(refused, WorkGraphError::NotFound { .. }),
                "{kind:?}: {refused:?}"
            );
            assert_eq!(refused.to_string(), item_read.to_string(), "{kind:?}");
        }
    }
}
