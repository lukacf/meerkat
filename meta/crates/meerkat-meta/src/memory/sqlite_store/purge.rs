//! Purge of a tombstoned record's content: the store half of
//! `meta/agent_memory/purge`.
//!
//! A purge blanks text and keeps rows. The record named, and every earlier
//! version it replaced, keep their id, scope, kind, trust, status and
//! timestamps, so `supersedes`, `derived_from`, audit and ledger references
//! stay valid. Their title, description, body, tags and the free text of
//! the verification claim are blanked, the content digest column is set to
//! a fixed value, the free text in their own audit rows (the op rationale
//! and a reviewer's rationale) is blanked, and so is the reason of each keep
//! that settled a usage-audit verdict on one of them. So is the rationale of
//! the usage-audit verdicts on them: the memory steward's words about a
//! record it judged dead weight, which can restate the record. No status is
//! added: a purged record is a tombstoned (or superseded) record with empty
//! text, which a binary that knows nothing of purges reads as such.
//!
//! The record's id is kept, and an id made by the store was derived from
//! the title and body the record was created with. A purge also leaves
//! every other place the text can live: copies that are records of their
//! own (a release successor, a promotion, a derived record), proposals,
//! staged batches, the steward's other notes (a pending promotion's
//! rationale, a dream's run notes), and the bytes the database file and its
//! write-ahead file still hold.
//!
//! A purge by a release that blanked no verdict rationale left those words
//! in the realm file. Every purge blanks what is left of them in its realm
//! file, and the start of a launch that speaks for its composition does so
//! for the launch's memory realm
//! ([`SqliteAgentMemoryStore::blank_rationale_left_on_purged_records`]).
//!
//! A verdict saved on a record after its purge, as a dream that read the
//! record before the purge saves it, is stored without its rationale
//! ([`RATIONALE_UNLESS_PURGED_SQL`]).

use std::collections::HashSet;

use rusqlite::{Connection, TransactionBehavior, params};

use super::{
    SqliteAgentMemoryStore, first_revision_id, load_record_of_scope, mint_token, now_ms,
    run_blocking, sql_err,
};
use crate::identity_first::agent_memory::{
    AgentMemoryError, AgentMemoryPurgeError, AgentMemoryPurgeResult,
};
use crate::memory::records::{MemoryAuthor, MemoryRecord, MemoryScope, RecordStatus};

/// The value the content digest column of a purged row holds: a fixed
/// value that is the digest of no content, so the exact-content guards (the
/// write-time duplicate check, the tombstone re-creation window) never
/// match it.
pub(crate) const PURGED_CONTENT_HASH: &str = "purged";

/// Whether `record` is a purged row: a retired record with no text. The
/// write paths refuse an empty title or body, so only a purge leaves one.
pub(crate) fn is_purged(record: &MemoryRecord) -> bool {
    matches!(
        record.status,
        RecordStatus::Tombstoned | RecordStatus::Superseded { .. }
    ) && record.title.is_empty()
        && record.body.is_empty()
}

/// [`is_purged`] as a condition on the `records` table, for a query that
/// already selects retired rows: true of a row that still holds text.
pub(crate) const ROW_NOT_PURGED_SQL: &str = "NOT (title = '' AND body = '')";

impl SqliteAgentMemoryStore {
    /// Blank the content of the tombstoned record `memory_id` of `scope`
    /// and of the earlier versions it replaced, in one transaction, with
    /// one audit row per record blanked. The same transaction blanks the
    /// rationale of the usage-audit verdicts on the purged records of the
    /// realm file ([`blank_rationale_of_purged_records`]), also when the
    /// record named was purged before and the call blanks no record.
    ///
    /// An unknown id and an id of another scope answer `purged: false`
    /// alike, so the call never confirms an id in a scope the caller did
    /// not name. A record that is not tombstoned is refused (the inner
    /// error): retiring a record and erasing it are two decisions.
    ///
    /// The transaction takes the write lock before it reads, as the
    /// quarantine review does, so what it checked is what it writes, also
    /// across processes that share the realm file.
    pub(super) fn purge_in_scope_blocking(
        &self,
        scope: &MemoryScope,
        memory_id: &str,
        author: &MemoryAuthor,
    ) -> Result<Result<AgentMemoryPurgeResult, AgentMemoryPurgeError>, AgentMemoryError> {
        let realm = scope.realm();
        self.with_realm_conn(realm, |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql_err)?;
            let Some(head) = load_record_of_scope(&tx, scope, memory_id)? else {
                return Ok(Ok(AgentMemoryPurgeResult::from_purged_ids(
                    memory_id,
                    Vec::new(),
                )));
            };
            if head.status != RecordStatus::Tombstoned {
                return Ok(Err(AgentMemoryPurgeError::NotTombstoned {
                    memory_id: memory_id.to_string(),
                    status: head.status.kind_str(),
                }));
            }
            // A purged record holds no review-by time. A forget by this
            // store dropped it already; one by a binary that knows no times
            // left its row, which goes here, by the record's id.
            super::review_by::drop_time_of_record(&tx, &first_revision_id(&tx, &head.id)?)?;
            let author = serde_json::to_value(author)
                .map_err(|err| AgentMemoryError::Parse(err.to_string()))?;
            let token = mint_token("purge");
            let now = now_ms();
            let mut purged_ids = Vec::new();
            let mut seen = HashSet::new();
            let mut next = Some(head);
            while let Some(record) = next {
                seen.insert(record.id.clone());
                next = replaced_predecessor(&tx, scope, &record, &seen)?;
                if is_purged(&record) {
                    continue;
                }
                let mut provenance = record.provenance.clone();
                provenance.verification = None;
                let provenance = serde_json::to_string(&provenance)
                    .map_err(|err| AgentMemoryError::Parse(err.to_string()))?;
                tx.execute(
                    "UPDATE records SET title = '', description = '', body = '', tags = '[]', \
                     provenance = ?1, content_hash = ?2 WHERE memory_id = ?3",
                    params![provenance, PURGED_CONTENT_HASH, record.id],
                )
                .map_err(sql_err)?;
                blank_audit_text(&tx, &record.id)?;
                // The reason of a keep that settled a usage-audit verdict on
                // this revision is its keeper's text about the record.
                super::audit_verdicts::blank_keep_reasons(&tx, &record.id)?;
                let detail = serde_json::json!({
                    "op": "purge",
                    "author": author,
                    "rationale": null,
                    "purged_with": memory_id,
                });
                tx.execute(
                    "INSERT INTO audit (stage_token, op_index, op_kind, memory_id, detail, \
                     applied_at_ms) VALUES (?1, ?2, 'purge', ?3, ?4, ?5)",
                    params![
                        token,
                        purged_ids.len() as i64,
                        record.id,
                        detail.to_string(),
                        now as i64,
                    ],
                )
                .map_err(sql_err)?;
                purged_ids.push(record.id.clone());
            }
            // The steward's words about a purged record go with its text:
            // the rationale of every usage-audit verdict on a purged record
            // of this realm file, the ones this purge blanked and any an
            // earlier purge left.
            blank_rationale_of_purged_records(&tx)?;
            tx.commit().map_err(sql_err)?;
            Ok(Ok(AgentMemoryPurgeResult::from_purged_ids(
                memory_id, purged_ids,
            )))
        })
    }

    /// How many usage-audit verdicts on a purged record still hold a
    /// rationale in the realm file of `realm`
    /// ([`rationale_of_purged_records`]): what a purge that blanked no such
    /// rationale left behind. Reads only.
    pub(crate) async fn rationale_left_on_purged_records(
        &self,
        realm: &str,
    ) -> Result<usize, AgentMemoryError> {
        let store = self.clone();
        let realm = realm.to_string();
        run_blocking(move || {
            store.with_realm_conn(&realm, |conn| rationale_of_purged_records(conn))
        })
        .await
    }

    /// Blank, in the realm file of `realm`, the rationale of every
    /// usage-audit verdict on a purged record
    /// ([`blank_rationale_of_purged_records`]): what a purge that blanked
    /// no such rationale left behind. Answers how many verdicts it blanked.
    pub(crate) async fn blank_rationale_left_on_purged_records(
        &self,
        realm: &str,
    ) -> Result<usize, AgentMemoryError> {
        let store = self.clone();
        let realm = realm.to_string();
        run_blocking(move || {
            store.with_realm_conn(&realm, |conn| blank_rationale_of_purged_records(conn))
        })
        .await
    }

    /// Test builds only: the columns of the realm file of `realm` that hold
    /// `text` in some row, as `table.column`, in order. The file is read
    /// through a connection of its own that can write nothing.
    #[cfg(test)]
    pub(crate) fn columns_holding_in_tests(
        &self,
        realm: &str,
        text: &str,
    ) -> Result<Vec<String>, AgentMemoryError> {
        let conn = Connection::open_with_flags(
            self.path_for_realm(realm),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(sql_err)?;
        let tables: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
                .map_err(sql_err)?;
            stmt.query_map([], |row| row.get(0))
                .map_err(sql_err)?
                .collect::<Result<_, _>>()
                .map_err(sql_err)?
        };
        let mut holding = std::collections::BTreeSet::new();
        for table in tables {
            let mut stmt = conn
                .prepare(&format!("SELECT * FROM \"{table}\""))
                .map_err(sql_err)?;
            let columns: Vec<String> = stmt
                .column_names()
                .into_iter()
                .map(str::to_string)
                .collect();
            let mut rows = stmt.query([]).map_err(sql_err)?;
            while let Some(row) = rows.next().map_err(sql_err)? {
                for (index, column) in columns.iter().enumerate() {
                    let held = match row.get_ref(index).map_err(sql_err)? {
                        rusqlite::types::ValueRef::Text(value)
                        | rusqlite::types::ValueRef::Blob(value) => {
                            String::from_utf8_lossy(value).contains(text)
                        }
                        _ => false,
                    };
                    if held {
                        holding.insert(format!("{table}.{column}"));
                    }
                }
            }
        }
        Ok(holding.into_iter().collect())
    }
}

/// A prior belongs to this history only if it was replaced by this record
/// in this scope. A quarantined edit can name a prior that stayed active,
/// or that a different edit replaced. Neither belongs to the purge.
fn replaced_predecessor(
    conn: &Connection,
    scope: &MemoryScope,
    record: &MemoryRecord,
    seen: &HashSet<String>,
) -> Result<Option<MemoryRecord>, AgentMemoryError> {
    let Some(prior_id) = record.supersedes.as_deref() else {
        return Ok(None);
    };
    // apply_batch_in_tx records the quarantine decision in the transaction
    // that inserts this successor. A later tombstone clears the prior's
    // status_detail but does not change this receipt. JSON null means the
    // prior was replaced; SQL NULL (a missing field) is not that evidence.
    let (receipts, quarantine): (i64, Option<String>) = conn
        .query_row(
            "SELECT count(*), min(json_type(detail, '$.quarantined')) FROM audit \
             WHERE memory_id = ?1 AND op_kind = 'supersede'",
            params![record.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_err)?;
    let unresolved = || AgentMemoryError::Parse("unresolved memory replacement history".into());
    if receipts == 1 && quarantine.as_deref() == Some("text") {
        return Ok(None);
    }
    let prior = load_record_of_scope(conn, scope, prior_id)?.ok_or_else(unresolved)?;
    match (receipts, quarantine.as_deref(), &prior.status) {
        // An older writer's intact forward link also proves replacement.
        (0 | 1, None | Some("null"), RecordStatus::Superseded { by }) if by == &record.id => {}
        (1, Some("null"), RecordStatus::Tombstoned) => {}
        _ => return Err(unresolved()),
    }
    if seen.contains(prior_id) {
        return Err(AgentMemoryError::Parse(
            "memory replacement history contains a cycle".to_string(),
        ));
    }
    Ok(Some(prior))
}

/// Blank the free text in the audit rows of `memory_id`: the op rationale
/// (the steward's words, or a reviewer's as the review wrote them into the
/// op), the reviewer's rationale a quarantine review keeps under `review`,
/// and the content digest that review was bound to. Each can quote the
/// record. The rows and their other fields stay (who decided what, and the
/// gate's reason), so a review's replay evidence still parses.
fn blank_audit_text(conn: &Connection, memory_id: &str) -> Result<(), AgentMemoryError> {
    let rows: Vec<(i64, String)> = {
        let mut stmt = conn
            .prepare("SELECT audit_id, detail FROM audit WHERE memory_id = ?1")
            .map_err(sql_err)?;
        stmt.query_map(params![memory_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(sql_err)?
            .collect::<Result<_, _>>()
            .map_err(sql_err)?
    };
    for (audit_id, detail) in rows {
        // A serde type error can quote the value being erased. Return the
        // shape error without including the audit content in the RPC error.
        let mut detail: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&detail)
            .map_err(|_| AgentMemoryError::Parse("unreadable memory audit detail".to_owned()))?;
        let mut changed = blank_text_field(detail.get_mut("rationale"));
        match detail.get_mut("review") {
            None | Some(serde_json::Value::Null) => {}
            Some(serde_json::Value::Object(review)) => {
                changed |= blank_text_field(review.get_mut("rationale"));
                if let Some(hash) = review.get_mut("expected_content_hash")
                    && hash.as_str() != Some(PURGED_CONTENT_HASH)
                {
                    *hash = serde_json::Value::String(PURGED_CONTENT_HASH.to_owned());
                    changed = true;
                }
            }
            Some(_) => {
                return Err(AgentMemoryError::Parse(
                    "unreadable memory audit review".to_owned(),
                ));
            }
        }
        if changed {
            conn.execute(
                "UPDATE audit SET detail = ?1 WHERE audit_id = ?2",
                params![serde_json::Value::Object(detail).to_string(), audit_id],
            )
            .map_err(sql_err)?;
        }
    }
    Ok(())
}

/// Set a free-text field of an audit detail to null. True when it held
/// something.
fn blank_text_field(field: Option<&mut serde_json::Value>) -> bool {
    match field {
        Some(value) if !value.is_null() => {
            *value = serde_json::Value::Null;
            true
        }
        _ => false,
    }
}

/// The verdicts whose rationale a purge blanks, as a condition on
/// `dream_audit_verdicts`: a rationale that still holds text, on a purged
/// record ([`is_purged`]).
const RATIONALE_OF_A_PURGED_RECORD_SQL: &str = "rationale <> '' AND EXISTS (\
     SELECT 1 FROM records AS purged \
     WHERE purged.memory_id = dream_audit_verdicts.record_id \
       AND purged.status_kind IN ('tombstoned', 'superseded') \
       AND purged.title = '' AND purged.body = '')";

/// The rationale a usage-audit verdict is stored with, as an expression over
/// two parameters of the statement that stores it: `?2`, the id of the
/// record the verdict is on, and `?4`, the steward's words. It is those
/// words, or no words when the record is purged ([`is_purged`]) at that
/// moment.
///
/// A dream reads its records, asks its model and saves its verdicts
/// afterwards, so a purge can fall between its read and its save. The words
/// about a purged record are not stored again: the verdict's row is kept,
/// with its run, verdict and time, and an empty rationale. The statement is
/// one write, which reads the record and stores the row in the same
/// transaction, so with a purge before it or after it no verdict on a
/// purged record holds a rationale.
pub(crate) const RATIONALE_UNLESS_PURGED_SQL: &str = "CASE WHEN EXISTS (\
     SELECT 1 FROM records AS purged \
     WHERE purged.memory_id = ?2 \
       AND purged.status_kind IN ('tombstoned', 'superseded') \
       AND purged.title = '' AND purged.body = '') \
     THEN '' ELSE ?4 END";

/// Blank the rationale of every usage-audit verdict on a purged record of
/// this realm file ([`is_purged`]): the memory steward's words about a
/// record it judged dead weight, which can restate the record. The verdict
/// rows stay, with their run, verdict and times. Answers how many it
/// blanked; a call that finds none changes nothing.
fn blank_rationale_of_purged_records(conn: &Connection) -> Result<usize, AgentMemoryError> {
    conn.execute(
        &format!(
            "UPDATE dream_audit_verdicts SET rationale = '' \
             WHERE {RATIONALE_OF_A_PURGED_RECORD_SQL}"
        ),
        [],
    )
    .map_err(sql_err)
}

/// How many usage-audit verdicts on a purged record of this realm file
/// still hold a rationale: what [`blank_rationale_of_purged_records`] would
/// blank. Reads only.
fn rationale_of_purged_records(conn: &Connection) -> Result<usize, AgentMemoryError> {
    let left: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM dream_audit_verdicts \
                 WHERE {RATIONALE_OF_A_PURGED_RECORD_SQL}"
            ),
            [],
            |row| row.get(0),
        )
        .map_err(sql_err)?;
    Ok(usize::try_from(left).unwrap_or(0))
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod verdict_rationale_tests;
