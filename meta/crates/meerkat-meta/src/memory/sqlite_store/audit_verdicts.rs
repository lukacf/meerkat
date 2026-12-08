//! The store half of the usage-audit verdicts
//! ([`crate::memory::verdicts`]): what settles a verdict, the page a
//! record's keeper reads, and the keep.
//!
//! A verdict judges one revision. It is settled where that revision is
//! retired, in the transaction that retires it ([`settle_for_op`], called
//! for every applied op of every batch), so no caller settles one itself
//! and none can forget to.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::{
    SqliteAgentMemoryStore, active_revision_of, first_revision_id, load_record, now_ms, sql_err,
};
use crate::identity_first::agent_memory::AgentMemoryError;
use crate::memory::capabilities::DreamAuditVerdict;
use crate::memory::records::{MemoryAuthor, MemoryId, MemoryScope};
use crate::memory::staged::{StagedBatchKind, StagedMutationBatch, StagedOp};
use crate::memory::verdicts::{
    DEAD_WEIGHT_VERDICT, KeepNotApplied, MAX_KEEP_REASON_BYTES, MAX_OPEN_VERDICTS_PAGE,
    OpenVerdictCursor, OpenVerdictsPage, ReadResolution, RecordUnderVerdict, VerdictKeepReceipt,
    VerdictResolution,
};

/// The most verdicts one open of a realm settles from their records'
/// status ([`settle_retired_at_open`]). What remains is settled at the next
/// open, so an open's work is bounded whatever the store holds.
pub(super) const SETTLED_AT_ONE_OPEN: usize = 4_096;

const VERDICT_COLUMNS: &str =
    "run_id, record_id, verdict, rationale, created_at_ms, resolved_at_ms, resolution";

/// [`VERDICT_COLUMNS`] of the table under the name `v`, for a statement
/// that joins it.
const VERDICT_COLUMNS_OF_V: &str = "v.run_id, v.record_id, v.verdict, v.rationale, \
     v.created_at_ms, v.resolved_at_ms, v.resolution";

fn verdict_of_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DreamAuditVerdict> {
    Ok(DreamAuditVerdict {
        run_id: row.get(0)?,
        record_id: row.get(1)?,
        verdict: row.get(2)?,
        rationale: row.get(3)?,
        created_at_ms: row.get(4)?,
        resolved_at_ms: row.get(5)?,
        resolution: row.get(6)?,
    })
}

fn stored(resolution: &VerdictResolution) -> Result<String, AgentMemoryError> {
    resolution
        .to_stored()
        .map_err(|err| AgentMemoryError::Parse(err.to_string()))
}

/// A stored time as SQLite keeps it.
fn sql_ms(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

/// Settle, in the caller's transaction, every open verdict on the revision
/// the applied `op` retired: the prior of a supersede that took effect, and
/// the revision a tombstone names. `applied` is the id the op answered (a
/// supersede's new revision). `held` says the batch's writes landed held for
/// review: a held supersede leaves its prior active, and its verdicts open.
/// The resolution names what happened and the batch's author.
pub(super) fn settle_for_op(
    conn: &Connection,
    batch: &StagedMutationBatch,
    op: &StagedOp,
    applied: &MemoryId,
    held: bool,
    at_ms: u64,
) -> Result<(), AgentMemoryError> {
    let (revision, resolution) = match op {
        StagedOp::Supersede { prior, .. } if !held => (
            prior,
            VerdictResolution::Superseded {
                successor: Some(applied.clone()),
                resolved_by: Some(batch.author.clone()),
            },
        ),
        StagedOp::Tombstone { id, .. } => (
            id,
            VerdictResolution::Tombstoned {
                resolved_by: Some(batch.author.clone()),
            },
        ),
        StagedOp::Create { .. }
        | StagedOp::Supersede { .. }
        | StagedOp::Retier { .. }
        | StagedOp::SetRank { .. } => return Ok(()),
    };
    conn.execute(
        "UPDATE dream_audit_verdicts SET resolved_at_ms = ?1, resolution = ?2 \
         WHERE record_id = ?3 AND resolved_at_ms IS NULL",
        params![sql_ms(at_ms), stored(&resolution)?, revision],
    )
    .map_err(sql_err)?;
    Ok(())
}

/// What one call of [`settle_retired`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SettledRetired {
    /// The verdicts it settled.
    pub(super) settled: usize,
    /// Whether more such verdicts stand open than its bound let it settle.
    pub(super) more: bool,
}

/// Settle, in the caller's transaction, open verdicts whose revision is
/// already superseded or tombstoned: at most `limit` of them, the oldest
/// first, and only those of the run `of_run` when one is named.
///
/// Such a verdict was left open by a writer that settled none when it
/// retired the record, or was queued on a revision that was retired before
/// it was queued. What happened is read from the record's status, and so is
/// the revision that replaced it. Nobody is named as the resolver: none was
/// recorded for it. The time is the record's own (when it was tombstoned,
/// or last changed), or the verdict's where the verdict came later.
///
/// A call that finds none writes nothing.
pub(super) fn settle_retired(
    conn: &Connection,
    of_run: Option<&str>,
    limit: usize,
) -> Result<SettledRetired, AgentMemoryError> {
    struct Retired {
        run_id: String,
        revision: String,
        judged_at_ms: i64,
        tombstoned: bool,
        successor: Option<String>,
        tombstoned_at_ms: Option<i64>,
        updated_at_ms: i64,
    }
    let fetch = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    let mut retired: Vec<Retired> = {
        let mut stmt = conn
            .prepare(
                "SELECT v.run_id, v.record_id, v.created_at_ms, r.status_kind, r.status_detail, \
                 r.tombstoned_at_ms, r.updated_at_ms \
                 FROM dream_audit_verdicts AS v JOIN records AS r ON r.memory_id = v.record_id \
                 WHERE v.resolved_at_ms IS NULL \
                   AND r.status_kind IN ('superseded', 'tombstoned') \
                   AND (?1 IS NULL OR v.run_id = ?1) \
                 ORDER BY v.created_at_ms ASC, v.run_id ASC, v.record_id ASC LIMIT ?2",
            )
            .map_err(sql_err)?;
        stmt.query_map(params![of_run, fetch], |row| {
            Ok(Retired {
                run_id: row.get(0)?,
                revision: row.get(1)?,
                judged_at_ms: row.get(2)?,
                tombstoned: row.get::<_, String>(3)? == "tombstoned",
                successor: row.get(4)?,
                tombstoned_at_ms: row.get(5)?,
                updated_at_ms: row.get(6)?,
            })
        })
        .map_err(sql_err)?
        .collect::<Result<_, _>>()
        .map_err(sql_err)?
    };
    let more = retired.len() > limit;
    retired.truncate(limit);
    for verdict in &retired {
        let (retired_at_ms, resolution) = if verdict.tombstoned {
            (
                verdict.tombstoned_at_ms.unwrap_or(verdict.updated_at_ms),
                VerdictResolution::Tombstoned { resolved_by: None },
            )
        } else {
            (
                verdict.updated_at_ms,
                VerdictResolution::Superseded {
                    successor: verdict.successor.clone(),
                    resolved_by: None,
                },
            )
        };
        conn.execute(
            "UPDATE dream_audit_verdicts SET resolved_at_ms = ?1, resolution = ?2 \
             WHERE run_id = ?3 AND record_id = ?4 AND resolved_at_ms IS NULL",
            params![
                retired_at_ms.max(verdict.judged_at_ms),
                stored(&resolution)?,
                verdict.run_id,
                verdict.revision,
            ],
        )
        .map_err(sql_err)?;
    }
    Ok(SettledRetired {
        settled: retired.len(),
        more,
    })
}

/// At a realm's open by a store that a launch which speaks for its
/// composition has told that it serves it: settle the open verdicts on
/// revisions that are already superseded or tombstoned ([`settle_retired`]),
/// at most [`SETTLED_AT_ONE_OPEN`] of them, and say how many in one log
/// line. A store written by a release that settled none on a record's change
/// holds such verdicts; an open that finds none writes nothing and says
/// nothing.
pub(super) fn settle_retired_at_open(
    conn: &mut Connection,
    realm: &str,
) -> Result<(), AgentMemoryError> {
    let tx = conn.transaction().map_err(sql_err)?;
    let SettledRetired { settled, more } = settle_retired(&tx, None, SETTLED_AT_ONE_OPEN)?;
    tx.commit().map_err(sql_err)?;
    if settled > 0 {
        tracing::info!(
            realm,
            settled,
            more_at_the_next_open = more,
            "agent memory: settled the open usage-audit verdicts of records that were already \
             rewritten or forgotten"
        );
    }
    Ok(())
}

/// At a realm's open by every other store: count the open verdicts that the
/// open of a launch which speaks for the composition would settle
/// ([`settle_retired_at_open`]) and say how many in one log line. Nothing is
/// written. A candidate launch certifies and leaves every change to the
/// authoritative launch; a store that no launch told what it serves (a
/// host's own open, the offline tools) does not know that it may change
/// anything. The verdicts stay open until the launch that speaks for the
/// composition serves the store and opens the realm. An open that finds
/// none says nothing.
pub(super) fn leave_retired_at_open(
    conn: &Connection,
    realm: &str,
) -> Result<usize, AgentMemoryError> {
    let left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM dream_audit_verdicts AS v \
             JOIN records AS r ON r.memory_id = v.record_id \
             WHERE v.resolved_at_ms IS NULL \
               AND r.status_kind IN ('superseded', 'tombstoned')",
            [],
            |row| row.get(0),
        )
        .map_err(sql_err)?;
    let left = usize::try_from(left).unwrap_or(0);
    if left > 0 {
        tracing::info!(
            realm,
            left,
            "agent memory: this open settles no usage-audit verdict: the open verdicts of \
             records that were already rewritten or forgotten are left to the open of the \
             launch that speaks for the composition"
        );
    }
    Ok(left)
}

/// Blank, in the caller's transaction, the reason of every keep that settled
/// a verdict on `revision`: a reason can quote the record it is about, and
/// this is called where that record's content is purged. Who kept it, and
/// when, stay.
pub(super) fn blank_keep_reasons(
    conn: &Connection,
    revision: &str,
) -> Result<(), AgentMemoryError> {
    let settled: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT run_id, resolution FROM dream_audit_verdicts \
                 WHERE record_id = ?1 AND resolution IS NOT NULL",
            )
            .map_err(sql_err)?;
        stmt.query_map(params![revision], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(sql_err)?
            .collect::<Result<_, _>>()
            .map_err(sql_err)?
    };
    for (run_id, resolution) in settled {
        let ReadResolution::Typed(VerdictResolution::Kept {
            reason,
            resolved_by,
        }) = ReadResolution::of(&resolution)
        else {
            continue;
        };
        if reason.is_empty() {
            continue;
        }
        let blanked = VerdictResolution::Kept {
            reason: String::new(),
            resolved_by,
        };
        conn.execute(
            "UPDATE dream_audit_verdicts SET resolution = ?1 WHERE run_id = ?2 AND record_id = ?3",
            params![stored(&blanked)?, run_id, revision],
        )
        .map_err(sql_err)?;
    }
    Ok(())
}

/// The open dead-weight verdicts on `revision`, oldest first.
fn open_verdicts_on(
    conn: &Connection,
    revision: &str,
) -> Result<Vec<DreamAuditVerdict>, AgentMemoryError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {VERDICT_COLUMNS} FROM dream_audit_verdicts \
             WHERE record_id = ?1 AND resolved_at_ms IS NULL AND verdict = ?2 \
             ORDER BY created_at_ms ASC, run_id ASC"
        ))
        .map_err(sql_err)?;
    let rows = stmt
        .query_map(params![revision, DEAD_WEIGHT_VERDICT], verdict_of_row)
        .map_err(sql_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
}

/// One page of the active records of `scope` that an open dead-weight
/// verdict stands against, read from one state of the store.
///
/// The order is the time each record's first open verdict was queued, then
/// the revision's id, and the page starts after `after`. A record's place
/// in that order does not move while it is listed: its open verdicts are
/// settled together or not at all, and a verdict queued later is not its
/// first. So a reader that follows the cursor is shown each record that
/// stays open once.
fn open_verdicts_page(
    conn: &Connection,
    scope: &MemoryScope,
    after: Option<&OpenVerdictCursor>,
    limit: usize,
) -> Result<OpenVerdictsPage, AgentMemoryError> {
    // Every stored time is at least 0, so -1 starts before the first.
    let (after_ms, after_revision) = after.map_or((-1, ""), |cursor| {
        let (at_ms, revision) = cursor.position();
        (sql_ms(at_ms), revision)
    });
    let fetch = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    let mut heads: Vec<(String, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT v.record_id, MIN(v.created_at_ms) FROM dream_audit_verdicts AS v \
                 JOIN records AS r ON r.memory_id = v.record_id \
                 WHERE v.resolved_at_ms IS NULL AND v.verdict = ?1 \
                   AND r.scope_kind = ?2 AND r.scope_key = ?3 AND r.status_kind = 'active' \
                 GROUP BY v.record_id \
                 HAVING MIN(v.created_at_ms) > ?4 \
                     OR (MIN(v.created_at_ms) = ?4 AND v.record_id > ?5) \
                 ORDER BY MIN(v.created_at_ms) ASC, v.record_id ASC LIMIT ?6",
            )
            .map_err(sql_err)?;
        stmt.query_map(
            params![
                DEAD_WEIGHT_VERDICT,
                scope.kind_str(),
                scope.key(),
                after_ms,
                after_revision,
                fetch,
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_err)?
        .collect::<Result<_, _>>()
        .map_err(sql_err)?
    };
    let more = heads.len() > limit;
    heads.truncate(limit);
    let mut records = Vec::with_capacity(heads.len());
    for (revision, _) in &heads {
        // The join read the row in this transaction.
        let Some(record) = load_record(conn, scope.realm(), revision)? else {
            continue;
        };
        let record_id = first_revision_id(conn, &record.id)?;
        let first_written_at_ms = if record_id == record.id {
            record.created_at_ms
        } else {
            conn.query_row(
                "SELECT created_at_ms FROM records WHERE memory_id = ?1",
                params![record_id],
                |row| row.get::<_, u64>(0),
            )
            .optional()
            .map_err(sql_err)?
            .unwrap_or(record.created_at_ms)
        };
        let turn_injections = conn
            .query_row(
                "SELECT COUNT(*) FROM injections WHERE record_id = ?1 AND surface = 'turn'",
                params![revision],
                |row| row.get::<_, u64>(0),
            )
            .map_err(sql_err)?;
        records.push(RecordUnderVerdict {
            record_id,
            first_written_at_ms,
            turn_injections,
            verdicts: open_verdicts_on(conn, revision)?,
            record,
        });
    }
    let next = more
        .then(|| heads.last())
        .flatten()
        .map(|(revision, first_judged_at_ms)| {
            OpenVerdictCursor::ending_at(
                u64::try_from(*first_judged_at_ms).unwrap_or(0),
                revision.clone(),
            )
        });
    Ok(OpenVerdictsPage { records, next })
}

impl SqliteAgentMemoryStore {
    /// [`crate::identity_first::agent_memory::AgentMemoryProvider::open_verdicts`].
    pub(super) fn open_verdicts_blocking(
        &self,
        scope: &MemoryScope,
        after: Option<&OpenVerdictCursor>,
        limit: usize,
    ) -> Result<OpenVerdictsPage, AgentMemoryError> {
        let limit = limit.clamp(1, MAX_OPEN_VERDICTS_PAGE);
        self.with_realm_conn(scope.realm(), |conn| {
            // One read transaction: the page is one state of the store.
            let tx = conn.transaction().map_err(sql_err)?;
            let page = open_verdicts_page(&tx, scope, after, limit)?;
            tx.commit().map_err(sql_err)?;
            Ok(page)
        })
    }

    /// [`crate::identity_first::agent_memory::AgentMemoryProvider::keep_record`]:
    /// the record's active revision is found and its open dead-weight
    /// verdicts are settled in one write transaction, so the keep settles
    /// the verdicts of the revision that is active when it is written.
    ///
    /// A keep is the keeper's own judgment of its record: it is asked of
    /// the store's write gate as a write of `resolved_by` is, and while the
    /// gate holds that keeper's writes for review the keep is not applied
    /// ([`KeepNotApplied::WritesHeld`]). No verdict is changed, so the
    /// record stays on the list of open verdicts a person reads and the
    /// usage audit judges the revision as before.
    pub(super) fn keep_record_blocking(
        &self,
        scope: &MemoryScope,
        memory_id: &str,
        reason: &str,
        resolved_by: MemoryAuthor,
    ) -> Result<Option<VerdictKeepReceipt>, AgentMemoryError> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(AgentMemoryError::InvalidRecord(
                "a keep states its reason".to_string(),
            ));
        }
        if reason.len() > MAX_KEEP_REASON_BYTES {
            return Err(AgentMemoryError::InvalidRecord(format!(
                "the reason of a keep is at most {MAX_KEEP_REASON_BYTES} bytes"
            )));
        }
        // A reason is text the store keeps, like a record's: the same
        // patterns are refused.
        if let Some(class) = crate::memory::secrets::detect_secret(reason) {
            return Err(AgentMemoryError::InvalidRecord(format!(
                "the reason matches the '{class}' secret pattern class: nothing was stored"
            )));
        }
        // Asked once, before the record is looked for: the gate's answer is
        // about the keeper, not about the record. A keep cites no evidence.
        let held = self.gate().and_then(|gate| {
            gate.quarantine_reason(&resolved_by, StagedBatchKind::FreshWrite, &[])
        });
        if let Some(held) = held {
            let receipt = self.with_realm_conn(scope.realm(), |conn| {
                // One read transaction, and nothing is written.
                let tx = conn.transaction().map_err(sql_err)?;
                // An id of another scope, an id no record has and a record
                // with no active revision are answered alike, as below.
                let Some(active) = active_revision_of(&tx, scope, memory_id)? else {
                    return Ok(None);
                };
                let record_id = first_revision_id(&tx, &active.id)?;
                tx.commit().map_err(sql_err)?;
                Ok(Some(VerdictKeepReceipt {
                    record_id,
                    revision_id: active.id,
                    settled: 0,
                    not_applied: Some(KeepNotApplied::WritesHeld {
                        reason: held.clone(),
                    }),
                }))
            })?;
            if receipt.is_some() {
                tracing::warn!(
                    realm = scope.realm(),
                    keeper = ?resolved_by,
                    reason = held.as_str(),
                    "agent memory: a keep was not applied: what its keeper writes is held for \
                     review, and the usage-audit verdict stays open"
                );
            }
            return Ok(receipt);
        }
        let resolution = stored(&VerdictResolution::Kept {
            reason: reason.to_string(),
            resolved_by,
        })?;
        self.with_realm_conn(scope.realm(), |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql_err)?;
            // An id of another scope, an id no record has and a record with
            // no active revision are answered alike.
            let Some(active) = active_revision_of(&tx, scope, memory_id)? else {
                return Ok(None);
            };
            let record_id = first_revision_id(&tx, &active.id)?;
            let settled = tx
                .execute(
                    "UPDATE dream_audit_verdicts SET resolved_at_ms = ?1, resolution = ?2 \
                     WHERE record_id = ?3 AND resolved_at_ms IS NULL AND verdict = ?4",
                    params![sql_ms(now_ms()), resolution, active.id, DEAD_WEIGHT_VERDICT],
                )
                .map_err(sql_err)?;
            tx.commit().map_err(sql_err)?;
            Ok(Some(VerdictKeepReceipt {
                record_id,
                revision_id: active.id,
                settled,
                not_applied: None,
            }))
        })
    }

    /// [`crate::memory::capabilities::MemoryPanelStore::kept_dream_audit_verdicts`]:
    /// the verdicts of `realm` that a keep settled on a revision that is
    /// still active, the newest keep first, at most `limit` of them.
    ///
    /// A keep is told from any other settlement by its stored resolution
    /// ([`ReadResolution`]), so the rows are read in order and the ones
    /// whose resolution reads as a keep are taken until `limit` is reached.
    /// A revision that was rewritten or forgotten since is not active, and
    /// its verdicts are not returned: none of a record whose content was
    /// purged is.
    pub(super) fn kept_verdicts_blocking(
        &self,
        realm: &str,
        limit: usize,
    ) -> Result<Vec<DreamAuditVerdict>, AgentMemoryError> {
        let limit = limit.max(1);
        self.with_realm_conn(realm, |conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {VERDICT_COLUMNS_OF_V} FROM dream_audit_verdicts AS v \
                     JOIN records AS r ON r.memory_id = v.record_id \
                     WHERE v.resolved_at_ms IS NOT NULL AND v.resolution IS NOT NULL \
                       AND r.status_kind = 'active' \
                     ORDER BY v.resolved_at_ms DESC, v.record_id ASC, v.run_id ASC"
                ))
                .map_err(sql_err)?;
            let mut rows = stmt.query([]).map_err(sql_err)?;
            let mut kept = Vec::new();
            while kept.len() < limit {
                let Some(row) = rows.next().map_err(sql_err)? else {
                    break;
                };
                let verdict = verdict_of_row(row).map_err(sql_err)?;
                if matches!(
                    ReadResolution::of_verdict(&verdict),
                    Some(ReadResolution::Typed(VerdictResolution::Kept { .. }))
                ) {
                    kept.push(verdict);
                }
            }
            Ok(kept)
        })
    }

    /// [`crate::memory::capabilities::StewardStore::kept_revisions`].
    pub(super) fn kept_revisions_blocking(
        &self,
        realm: &str,
        revisions: &[String],
    ) -> Result<BTreeSet<String>, AgentMemoryError> {
        /// Ids asked for in one statement.
        const IDS_PER_STATEMENT: usize = 256;
        if revisions.is_empty() {
            return Ok(BTreeSet::new());
        }
        self.with_realm_conn(realm, |conn| {
            let mut kept = BTreeSet::new();
            for ids in revisions.chunks(IDS_PER_STATEMENT) {
                let placeholders = vec!["?"; ids.len()].join(", ");
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT record_id, resolution FROM dream_audit_verdicts \
                         WHERE resolved_at_ms IS NOT NULL AND resolution IS NOT NULL \
                           AND record_id IN ({placeholders})"
                    ))
                    .map_err(sql_err)?;
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(ids.iter()), |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map_err(sql_err)?;
                for row in rows {
                    let (revision, resolution) = row.map_err(sql_err)?;
                    if matches!(
                        ReadResolution::of(&resolution),
                        ReadResolution::Typed(VerdictResolution::Kept { .. })
                    ) {
                        kept.insert(revision);
                    }
                }
            }
            Ok(kept)
        })
    }

    /// Test builds only: every verdict of `realm`, the settled ones too, by
    /// run and revision.
    #[cfg(test)]
    pub(crate) fn verdict_rows_in_tests(
        &self,
        realm: &str,
    ) -> Result<Vec<DreamAuditVerdict>, AgentMemoryError> {
        self.with_realm_conn(realm, |conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {VERDICT_COLUMNS} FROM dream_audit_verdicts \
                     ORDER BY run_id ASC, record_id ASC"
                ))
                .map_err(sql_err)?;
            let rows = stmt.query_map([], verdict_of_row).map_err(sql_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
        })
    }
}
