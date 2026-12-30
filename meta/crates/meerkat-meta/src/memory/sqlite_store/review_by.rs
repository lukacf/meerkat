//! Review-by times: the time after which a record is due for a second look.
//!
//! A record whose time has passed is still a record. It is recalled, listed
//! and injected as before; wherever the store orders records for a reader it
//! is placed after the records whose time has not passed, and nothing is
//! deleted, withdrawn or hidden by a time.
//!
//! The times are kept beside the memory tables, in a schema domain of their
//! own in the same realm file. The released `meta-memory` domain is not
//! touched: none of its tables changes, the side table holds no foreign key
//! into it and no trigger on it, and a binary that knows nothing of
//! review-by times never reads or writes the side table. Opening a realm
//! file and reading from it do not create the side storage. The first time
//! that is set does, so a file in which no time was ever set is the file a
//! release before review-by times wrote.
//!
//! A row is keyed by the record's id (the id of its first revision), which
//! no edit changes, and names the revision that was the record's active one
//! when the time was last written. An edit leaves that pointer behind,
//! whichever binary makes it; a read follows the record forward from the
//! pointer to its active revision. A record that is forgotten loses its
//! time in the transaction that forgets it. A binary that knows nothing of
//! the side table leaves the row behind when it forgets a record: the row
//! then names no active revision and no read answers it.
//!
//! A side storage of a later version than this build knows is what a step
//! back from a later release leaves. This build then does what a release
//! before review-by times does with the file: it reads no time, so every
//! reader gets the order it had before them, and a forget or a purge
//! leaves the side table alone. It writes no time either, and says so to
//! whoever asks for one. An open of such a file says it once in the log.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::{
    SqliteAgentMemoryStore, active_revision_of, first_revision_id, held_revision_of, json_string,
    now_ms, sql_err, sqlite_store_err,
};
use crate::identity_first::agent_memory::{
    AgentMemoryError, RecordReviewBy, ReviewByOutcome, review_by_later_storage_sentence,
};
use crate::memory::records::{MemoryAuthor, MemoryId, MemoryScope};
use crate::memory::staged::StagedBatchKind;

/// The version of the side storage this build reads and writes. A realm
/// file whose storage is of a later version is one a later release left.
pub(crate) const REVIEW_BY_STORAGE_VERSION: i64 = 1;

/// The schema domain of the review-by times in a realm file: one table.
///
/// It is a domain of its own beside the released `meta-memory` domain. Its
/// one object shares no name with an object of that domain, so each domain's
/// catalog check reads its own objects only, and a release that knows only
/// `meta-memory` opens a file that holds both.
pub(crate) const META_MEMORY_REVIEW_BY_DOMAIN: meerkat_sqlite::SchemaDomain =
    meerkat_sqlite::SchemaDomain {
        name: "meta-memory-review-by",
        migrations: &[meerkat_sqlite::Migration {
            version: REVIEW_BY_STORAGE_VERSION,
            name: "review-by-times",
            apply: migration_0001_review_by_times,
        }],
        initialize_current: migration_0001_review_by_times,
        allowed_existing_versions: &[REVIEW_BY_STORAGE_VERSION],
        bridge_recoverable_versions: &[],
        released_predecessors: &[],
        owned_objects: &[meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "memory_review_by",
        }],
        retired_objects: &[],
    };

/// `memory_review_by` holds one row per record that has a time. `record_id`
/// is the record's id; `revision_id` is the record's active revision when
/// the row was last written; `set_by` is the author of that write, as the
/// memory tables store an author.
fn migration_0001_review_by_times(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS memory_review_by (
            record_id    TEXT PRIMARY KEY,
            revision_id  TEXT NOT NULL,
            review_by_ms INTEGER NOT NULL,
            set_at_ms    INTEGER NOT NULL,
            set_by       TEXT NOT NULL
        );",
    )
}

/// What a realm file holds of the side storage.
enum ReviewByStorage {
    /// None: no time was ever set in this file.
    Absent,
    /// The storage this build reads and writes.
    Readable,
    /// A storage of a later version than this build knows, as a step back
    /// from a later release leaves it. Memory goes on working without
    /// times: nothing is read from such storage, so every reader is
    /// answered the order it had before review-by times, which is what a
    /// release before them does with such a file, and nothing is written
    /// to it.
    Later {
        stored_version: i64,
        known_version: i64,
    },
}

/// What the realm file holds of the side storage. A read asks this first
/// and answers "no time" for a file without the storage and for one whose
/// storage is of a later version, creating nothing. A storage of this
/// build's own version that it cannot read (a table that is not this
/// schema) is an error, never "none".
///
/// The ledger's check and the version it found are one read: the later
/// version is the one the check refused, not a second look at the row.
fn review_by_storage(conn: &Connection) -> Result<ReviewByStorage, AgentMemoryError> {
    match meerkat_sqlite::preflight_domain_version(conn, &META_MEMORY_REVIEW_BY_DOMAIN) {
        Ok(Some(_)) => Ok(ReviewByStorage::Readable),
        Ok(None) => Ok(ReviewByStorage::Absent),
        Err(meerkat_sqlite::SqliteStoreError::SchemaFromTheFuture {
            found, supported, ..
        }) => Ok(ReviewByStorage::Later {
            stored_version: found,
            known_version: supported,
        }),
        Err(other) => Err(sqlite_store_err(other)),
    }
}

/// Say once, as a realm file is opened, that its storage of the times is of
/// a later version than this build knows. It is one read of the ledger and
/// writes nothing. Any other state of the storage is said by no line here:
/// a read answers it.
pub(super) fn warn_of_a_later_storage(conn: &Connection, realm: &str) {
    if let Ok(ReviewByStorage::Later {
        stored_version,
        known_version,
    }) = review_by_storage(conn)
    {
        tracing::warn!(
            realm,
            stored_version,
            known_version,
            "agent memory: {}",
            review_by_later_storage_sentence(stored_version, known_version)
        );
    }
}

/// Give the realm file its side storage where it has none, and check the
/// one it has. Only a write of a time calls this, before its own
/// transaction: the ledger's runner owns the transaction that creates a
/// domain, and of two connections that both find none the second creates
/// nothing.
///
/// `Some((stored, known))` where the ledger refuses because the storage is
/// of a later version than this build knows: nothing was made or changed.
fn provision_review_by_storage(
    conn: &mut Connection,
) -> Result<Option<(i64, i64)>, AgentMemoryError> {
    match meerkat_sqlite::apply_domain_migrations(conn, &META_MEMORY_REVIEW_BY_DOMAIN) {
        Ok(_) => Ok(None),
        Err(meerkat_sqlite::SqliteStoreError::SchemaFromTheFuture {
            found, supported, ..
        }) => Ok(Some((found, supported))),
        Err(other) => Err(sqlite_store_err(other)),
    }
}

/// The record `memory_id` names in `scope` and its active revision, in that
/// order. Any revision's id names its record, as it does for an edit.
///
/// A record of another scope is refused with the words an unknown id is
/// refused with, so a call learns nothing of a scope it did not name. A
/// record that is held for review has no active revision and takes no time
/// until it is released.
fn record_and_active_revision(
    conn: &Connection,
    scope: &MemoryScope,
    memory_id: &str,
) -> Result<(MemoryId, MemoryId), AgentMemoryError> {
    let Some(active) = active_revision_of(conn, scope, memory_id)? else {
        let held = held_revision_of(conn, scope, memory_id)?.is_some();
        return Err(AgentMemoryError::InvalidRecord(if held {
            format!(
                "record '{memory_id}' is held for review: it takes a review-by time once it is \
                 released"
            )
        } else {
            format!("record '{memory_id}' is not a record of the requested scope, or was forgotten")
        }));
    };
    Ok((first_revision_id(conn, &active.id)?, active.id))
}

/// One row of the side table with what the `records` row its pointer names
/// says of that revision.
struct SideRow {
    record_id: MemoryId,
    revision_id: MemoryId,
    review_by_ms: i64,
    set_at_ms: i64,
    set_by: String,
    status_kind: String,
    status_detail: Option<String>,
}

/// The time of each record of `scope` that holds one and has an active
/// revision, in the order of the records' ids. A file without the side
/// storage answers none, and so does a file whose storage is of a later
/// version than this build knows; nothing is created.
///
/// The read starts from the side rows: one statement joins each to the
/// `records` row its pointer names, by primary key, and keeps the rows of
/// `scope`. A pointer that is the active revision is answered as it is. One
/// that an edit left behind is followed to the active revision
/// ([`active_revision_from`]).
pub(super) fn scope_review_by(
    conn: &Connection,
    scope: &MemoryScope,
) -> Result<Vec<RecordReviewBy>, AgentMemoryError> {
    // No storage, or one of a later version: no times.
    if !matches!(review_by_storage(conn)?, ReviewByStorage::Readable) {
        return Ok(Vec::new());
    }
    let rows: Vec<SideRow> = {
        let mut stmt = conn
            .prepare(
                "SELECT side.record_id, side.revision_id, side.review_by_ms, side.set_at_ms, \
                 side.set_by, pointed.status_kind, pointed.status_detail \
                 FROM memory_review_by AS side \
                 JOIN records AS pointed ON pointed.memory_id = side.revision_id \
                 WHERE pointed.scope_kind = ?1 AND pointed.scope_key = ?2 \
                 ORDER BY side.record_id",
            )
            .map_err(sql_err)?;
        stmt.query_map(params![scope.kind_str(), scope.key()], |row| {
            Ok(SideRow {
                record_id: row.get(0)?,
                revision_id: row.get(1)?,
                review_by_ms: row.get(2)?,
                set_at_ms: row.get(3)?,
                set_by: row.get(4)?,
                status_kind: row.get(5)?,
                status_detail: row.get(6)?,
            })
        })
        .map_err(sql_err)?
        .collect::<Result<_, _>>()
        .map_err(sql_err)?
    };
    let mut times = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(revision_id) = active_revision_from(
            conn,
            scope,
            row.revision_id,
            row.status_kind,
            row.status_detail,
        )?
        else {
            continue;
        };
        let stored_time = |value: i64| {
            u64::try_from(value)
                .map_err(|_| AgentMemoryError::Parse("unreadable review-by time".to_string()))
        };
        let set_by: MemoryAuthor = serde_json::from_str(&row.set_by)
            .map_err(|_| AgentMemoryError::Parse("unreadable review-by author".to_string()))?;
        times.push(RecordReviewBy {
            record_id: row.record_id,
            revision_id,
            review_by_ms: stored_time(row.review_by_ms)?,
            set_at_ms: stored_time(row.set_at_ms)?,
            set_by,
        });
    }
    Ok(times)
}

/// The active revision of the record that the revision `pointer` belongs
/// to, given the status the side read found at `pointer`.
///
/// A superseded revision names the revision that replaced it
/// (`status_detail`), so the way forward is one read by primary key for each
/// edit since the pointer was written. A revision that was withdrawn keeps
/// no such link: from there the store's own rule finds the record's active
/// revision ([`active_revision_of`]), which reads the scope's revisions.
/// `None` when the record has no active revision (it was forgotten, by a
/// binary that left the row behind).
fn active_revision_from(
    conn: &Connection,
    scope: &MemoryScope,
    pointer: MemoryId,
    status_kind: String,
    status_detail: Option<String>,
) -> Result<Option<MemoryId>, AgentMemoryError> {
    let mut revision = pointer;
    let mut status_kind = status_kind;
    let mut status_detail = status_detail;
    let mut seen = BTreeSet::from([revision.clone()]);
    loop {
        match status_kind.as_str() {
            "active" => return Ok(Some(revision)),
            // A revision held for review is no active revision, and no
            // revision replaced it.
            "quarantined" => return Ok(None),
            "superseded" => {
                let Some(next) = status_detail
                    .take()
                    .filter(|next| seen.insert(next.clone()))
                else {
                    break;
                };
                let step: Option<(String, Option<String>, bool)> = conn
                    .query_row(
                        "SELECT status_kind, status_detail, \
                         scope_kind IS ?2 AND scope_key IS ?3 \
                         FROM records WHERE memory_id = ?1",
                        params![next, scope.kind_str(), scope.key()],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()
                    .map_err(sql_err)?;
                match step {
                    Some((kind, detail, true)) => {
                        revision = next;
                        status_kind = kind;
                        status_detail = detail;
                    }
                    // No such revision, or one of another scope: the way
                    // ends, as the store's own rule ends there.
                    Some((_, _, false)) | None => return Ok(None),
                }
            }
            _ => break,
        }
    }
    Ok(active_revision_of(conn, scope, &revision)?.map(|record| record.id))
}

/// The active revisions of `scope` whose record holds a time that has
/// passed at `now`. A time is past once `now` is later than it.
pub(super) fn past_due_revisions(
    conn: &Connection,
    scope: &MemoryScope,
    now: u64,
) -> Result<HashSet<MemoryId>, AgentMemoryError> {
    Ok(scope_review_by(conn, scope)?
        .into_iter()
        .filter(|time| time.review_by_ms < now)
        .map(|time| time.revision_id)
        .collect())
}

/// Whether `revision_id` is stored as an active revision: the one revision
/// of its record that a forget of the record withdraws.
pub(super) fn is_active_revision(
    conn: &Connection,
    revision_id: &str,
) -> Result<bool, AgentMemoryError> {
    let active: Option<bool> = conn
        .query_row(
            "SELECT status_kind = 'active' FROM records WHERE memory_id = ?1",
            params![revision_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql_err)?;
    Ok(active.unwrap_or(false))
}

/// Drop the time of the record `record_id`, in the caller's transaction. A
/// file without the side storage has none to drop, and nothing is created.
/// A storage of a later version than this build knows is not touched: the
/// forget or the purge that calls this does what a release before
/// review-by times does on such a file.
pub(super) fn drop_time_of_record(
    conn: &Connection,
    record_id: &str,
) -> Result<(), AgentMemoryError> {
    // No storage, or one of a later version: nothing to drop here.
    if !matches!(review_by_storage(conn)?, ReviewByStorage::Readable) {
        return Ok(());
    }
    conn.execute(
        "DELETE FROM memory_review_by WHERE record_id = ?1",
        params![record_id],
    )
    .map_err(sql_err)?;
    Ok(())
}

impl SqliteAgentMemoryStore {
    /// Set, move or clear (`None`) the review-by time of the record
    /// `memory_id` names in `scope`.
    ///
    /// The write gate is asked first what it would do to a record `author`
    /// wrote now. The gate answers from the host's own facts (whether the
    /// author's session has read untrusted content, and the host's posture
    /// for what a model writes), never from anything the call supplies.
    /// Where it would hold that record for review, no time is set, moved or
    /// cleared: a time changes what a reader is shown first, and a time has
    /// no held form for anyone to review. The answer then names the gate's
    /// reason and nothing of the record, whether or not `memory_id` names
    /// one, so a held author learns nothing from it. An author the gate does
    /// not hold, and every author that is no model, goes on.
    ///
    /// The realm's storage of the times is read next. One of a later
    /// version than this build knows takes no write: the answer names both
    /// versions and nothing of the record, whether or not `memory_id` names
    /// one, and nothing is set, moved or cleared.
    ///
    /// The record is found after that: a call that names no record of
    /// `scope` is refused in one form, whether another scope holds the id
    /// or none does, and creates nothing.
    ///
    /// The time is written under the write lock with the revision that is
    /// active then, also across processes that share the realm file.
    pub(super) fn set_review_by_blocking(
        &self,
        scope: &MemoryScope,
        memory_id: &str,
        review_by_ms: Option<u64>,
        author: MemoryAuthor,
    ) -> Result<ReviewByOutcome, AgentMemoryError> {
        let memory_id = memory_id.trim().to_string();
        if memory_id.is_empty() {
            return Err(AgentMemoryError::InvalidRecord(
                "memory_id must not be empty".to_string(),
            ));
        }
        let stored_time = review_by_ms
            .map(|time| {
                i64::try_from(time).map_err(|_| {
                    AgentMemoryError::InvalidRecord(
                        "the review-by time is later than a time this store keeps".to_string(),
                    )
                })
            })
            .transpose()?;
        if author.is_llm()
            && let Some(reason) = self
                .gate()
                .and_then(|gate| gate.quarantine_reason(&author, StagedBatchKind::FreshWrite, &[]))
        {
            return Ok(ReviewByOutcome::Held { reason });
        }
        self.with_realm_conn(scope.realm(), |conn| {
            if let ReviewByStorage::Later {
                stored_version,
                known_version,
            } = review_by_storage(conn)?
            {
                return Ok(ReviewByOutcome::LaterStorage {
                    stored_version,
                    known_version,
                });
            }
            let (record_id, _) = record_and_active_revision(conn, scope, &memory_id)?;
            let Some(stored_time) = stored_time else {
                drop_time_of_record(conn, &record_id)?;
                return Ok(ReviewByOutcome::Set {
                    record_id,
                    review_by_ms: None,
                });
            };
            // Another process may have stepped the storage on since it was
            // read above: the ledger then refuses the provisioning, and the
            // answer is the one a later storage gets.
            if let Some((stored_version, known_version)) = provision_review_by_storage(conn)? {
                return Ok(ReviewByOutcome::LaterStorage {
                    stored_version,
                    known_version,
                });
            }
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql_err)?;
            let (record_id, revision_id) = record_and_active_revision(&tx, scope, &memory_id)?;
            tx.execute(
                "INSERT INTO memory_review_by \
                 (record_id, revision_id, review_by_ms, set_at_ms, set_by) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(record_id) DO UPDATE SET \
                 revision_id = excluded.revision_id, review_by_ms = excluded.review_by_ms, \
                 set_at_ms = excluded.set_at_ms, set_by = excluded.set_by",
                params![
                    record_id,
                    revision_id,
                    stored_time,
                    now_ms() as i64,
                    json_string(&author)?,
                ],
            )
            .map_err(sql_err)?;
            tx.commit().map_err(sql_err)?;
            Ok(ReviewByOutcome::Set {
                record_id,
                review_by_ms,
            })
        })
    }

    /// The time of each record of `scope` that holds one and has an active
    /// revision.
    pub(super) fn review_by_of_blocking(
        &self,
        scope: &MemoryScope,
    ) -> Result<Vec<RecordReviewBy>, AgentMemoryError> {
        self.with_realm_conn(scope.realm(), |conn| scope_review_by(conn, scope))
    }
}
