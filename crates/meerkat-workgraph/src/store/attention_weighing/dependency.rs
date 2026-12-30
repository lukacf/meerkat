//! A close can release a different item without writing it. Keep the
//! closing event's position on that item's existing ledger rows. A hint
//! can be lost, repeated or reordered without changing this evidence.
//! This write starts no turn and moves no item revision or ordinary mark.

use super::*;
use crate::WorkGraphDependenciesReady;

fn attribution(
    mark: &AttentionItemWriteMark,
) -> Option<(&AttentionWriteAttribution, DateTime<Utc>)> {
    let (by, now) = mark.mark.as_ref()?;
    match by.writer()? {
        AttentionWriter::Member(key) if key.kind == WorkOwnerKind::Agent => {}
        AttentionWriter::HostOperator { principal }
            if WorkOwnerKey::principal(principal).is_ok() => {}
        _ => return None,
    }
    Some((by, *now))
}

/// A session doesn't prove which member owns it. A bare agent id and a
/// mob member id also cannot prove they name different agents.
fn distinct_member(
    binding: &WorkAttentionBinding,
    mark: &AttentionItemWriteMark,
    by: &AttentionWriteAttribution,
) -> Result<bool, AttentionMarkedWriteError> {
    let target = binding.target.owner_key()?;
    if target.kind != WorkOwnerKind::Agent
        || record_is_the_writers_own(binding, by, &mark.writers_sessions)?
    {
        return Ok(false);
    }
    Ok(match by.writer() {
        Some(AttentionWriter::Member(writer)) => {
            writer.as_mob_agent().is_some() == target.as_mob_agent().is_some()
        }
        Some(AttentionWriter::HostOperator { .. }) => true,
        None => false,
    })
}

/// Compute the evidence under the same lock or transaction as the close.
/// Exchange depth comes from the pursuers of the released item. Neither
/// a pending start nor the coverage of a completed one is changed here.
fn observations(
    mark: &AttentionItemWriteMark,
    epoch: u64,
    rows: &[(&WorkAttentionBinding, &AttentionLedgerRow)],
) -> Result<AttentionItemWriteMarks, AttentionMarkedWriteError> {
    let mut updates = AttentionItemWriteMarks::default();
    let Some((by, _)) = attribution(mark) else {
        return Ok(updates);
    };
    let exchange = ExchangeWrite::of(
        by,
        &mark.writers_sessions,
        rows.iter().map(|(binding, row)| (*binding, Some(*row))),
    )?;
    for &(binding, row) in rows {
        if binding.mode != WorkAttentionMode::Pursue
            || !distinct_member(binding, mark, by)?
            || binding.status.is_terminal()
        {
            continue;
        }
        let mut weighing = row.weighing;
        weighing.dependency.owed_depth = exchange.on_anothers_record(weighing).exchange_owed_depth;
        let next = next_row(binding, Some(row), weighing, epoch);
        let work = &binding.work_ref;
        updates.0.push((
            attention_key(&work.realm_id, &work.namespace, &binding.binding_id),
            next,
        ));
    }
    Ok(updates)
}

fn current(
    ready: &WorkGraphDependenciesReady,
    id: &WorkItemId,
    binding_id: &str,
    binding: &WorkAttentionBinding,
    row: &AttentionLedgerRow,
    epoch: u64,
) -> bool {
    let work = &binding.work_ref;
    row.epoch == epoch
        && binding_id == binding.binding_id.as_str()
        && work.realm_id == ready.realm_id()
        && work.namespace == *ready.namespace()
        && work.item_id == *id
        && row_names_binding(&row.item_id, &row.target_key, binding)
}

impl MemoryWorkGraphState {
    pub(in crate::store) fn dependency_marks(
        &self,
        ready: Option<&WorkGraphDependenciesReady>,
        mark: &AttentionItemWriteMark,
    ) -> Result<AttentionItemWriteMarks, AttentionMarkedWriteError> {
        let mut marks = AttentionItemWriteMarks::default();
        let (Some(ready), Some(_), Some(_)) =
            (ready, attribution(mark), &self.attention_continuity_witness)
        else {
            return Ok(marks);
        };
        let Ok((epoch, _)) = self.carried_continuity_for_a_read() else {
            return Ok(marks);
        };
        let mut grouped = std::collections::BTreeMap::<_, Vec<_>>::new();
        for (key, row) in &self.attention_weighing {
            if key.0 != ready.realm_id() || key.1 != *ready.namespace() {
                continue;
            }
            let Some(binding) = self.attention.get(key) else {
                continue;
            };
            let id = &binding.work_ref.item_id;
            if ready.items().contains(id) && current(ready, id, key.2.as_str(), binding, row, epoch)
            {
                grouped.entry(id).or_default().push((binding, row));
            }
        }
        for rows in grouped.values() {
            marks.0.extend(observations(mark, epoch, rows)?.0);
        }
        Ok(marks)
    }

    /// Called immediately after appending the close, before any attention
    /// stop events. Never use a sequence supplied by a caller.
    pub(in crate::store) fn apply_dependency_marks(&mut self, mut marks: AttentionItemWriteMarks) {
        let seq = self.store_sequence();
        for (_, next) in &mut marks.0 {
            next.weighing.dependency.latest = seq;
        }
        self.apply_item_write_marks(marks);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl SqliteWorkGraphStore {
    /// The same event position as Memory, read on the writing connection
    /// immediately after the close. A failed ledger CAS rolls the close back.
    pub(crate) fn record_dependencies_tx(
        &self,
        conn: &Connection,
        ready: Option<&WorkGraphDependenciesReady>,
        mark: &AttentionItemWriteMark,
    ) -> Result<(), AttentionMarkedWriteError> {
        let (Some(ready), Some((_, now)), Some(witness)) = (
            ready,
            attribution(mark),
            self.attention_continuity_witness(),
        ) else {
            return Ok(());
        };
        let (epoch, continuity) = match carried_continuity_for_a_read_in(conn, Some(witness)) {
            Ok(carried) => carried,
            Err(AttentionLedgerError::Store(error)) => return Err((*error).into()),
            Err(_) => return Ok(()),
        };
        let seq = continuity.store.store_sequence;
        for id in ready.items() {
            let rows =
                list_ledger_rows_of_item(conn, ready.realm_id(), ready.namespace(), id.as_str())?;
            if rows.is_empty() {
                continue;
            }
            let Some(item) = select_item(conn, ready.realm_id(), ready.namespace(), id)? else {
                continue;
            };
            let mut records = Vec::with_capacity(rows.len());
            for (binding_id, row) in rows {
                let Some(binding) = stored_binding_of_record(conn, &item, &binding_id)? else {
                    continue;
                };
                let Some(row) = row else {
                    if binding.status.is_terminal() {
                        continue;
                    }
                    return Err(AttentionMarkedWriteError::mark_not_made(
                        Some(&binding_id),
                        "the dependent binding's weighing record cannot be read",
                    ));
                };
                if current(ready, id, &binding_id, &binding, &row, epoch) {
                    records.push((binding, row));
                }
            }
            let refs: Vec<_> = records
                .iter()
                .map(|(binding, row)| (binding, row))
                .collect();
            for ((realm, namespace, binding_id), mut next) in observations(mark, epoch, &refs)?.0 {
                next.weighing.dependency.latest = seq;
                write_ledger_row(
                    conn,
                    &realm,
                    &namespace,
                    binding_id.as_str(),
                    &next,
                    Some(next.row_revision - 1),
                    now,
                )
                .map_err(|error| match error {
                    AttentionLedgerError::Store(error) => AttentionMarkedWriteError::Write(*error),
                    other => AttentionMarkedWriteError::mark_not_made(
                        Some(binding_id.as_str()),
                        format!("{other:?}"),
                    ),
                })?;
            }
        }
        Ok(())
    }
}
