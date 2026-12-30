//! Transactional SQLite representation of the one approval document.
//! The public document API still reads and replaces ordinary snapshots.
//! The head is its only discoverable key. Private rows live outside the
//! realm_document/ namespace, in the same database and transaction. The
//! store never interprets a verdict or computes an approval transition.

use super::{Connection, MetadataStoreError, SqliteMetadataStore};
use crate::gating_persistence::{GATING_STATE_DOCUMENT, Stored};
use crate::runtime::gating::rows::{Delta, PREFIX, Patch, assemble};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::sync::Arc;

// Bound parameters for user data. The empty mob and fixed key prefix
// match the realm document's own primary key in meta_metadata.
const SELECT_HEAD: &str = "SELECT value FROM meta_metadata WHERE mob_id='' AND key=?1";
const DELETE_PARTS: &str =
    "DELETE FROM meta_metadata WHERE mob_id='' AND key GLOB 'approval_rows/*'";
const UPSERT: &str = "INSERT INTO meta_metadata(mob_id,key,value) VALUES('',?1,?2)
    ON CONFLICT(mob_id,key) DO UPDATE SET value=excluded.value";
const ERASE: &str = "DELETE FROM meta_metadata WHERE mob_id='' AND key=?1";

fn head_key() -> String {
    super::realm_document_row_key(GATING_STATE_DOCUMENT)
}

fn sqlite(error: rusqlite::Error) -> MetadataStoreError {
    MetadataStoreError::Io(format!("approval rows: {error}"))
}

/// A point-in-time read. Release the database before decoding on startup.
struct Read {
    head: Option<String>,
    parts: Vec<(String, String)>,
}

impl Read {
    fn from_transaction(conn: &Connection) -> Result<Self, MetadataStoreError> {
        let head = conn
            .query_row(SELECT_HEAD, [head_key()], |row| row.get(0))
            .optional()
            .map_err(sqlite)?;
        let mut query = conn
            .prepare_cached(
                "SELECT substr(key,length('approval_rows/')+1),value FROM meta_metadata
             WHERE mob_id='' AND key GLOB 'approval_rows/*'",
            )
            .map_err(sqlite)?;
        let parts = query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(sqlite)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite)?;
        Ok(Self { head, parts })
    }

    fn into_stored(self) -> Result<Stored, MetadataStoreError> {
        let Some(header) = self
            .head
            .as_deref()
            .and_then(|raw| raw.strip_prefix(PREFIX))
        else {
            if !self.parts.is_empty() {
                return Err(MetadataStoreError::Decode(
                    "approval rows without a matching head".into(),
                ));
            }
            return Stored::from_document(self.head);
        };
        let (state, edits) =
            assemble(header, self.parts).map_err(|why| MetadataStoreError::Decode(why.into()))?;
        Ok(Stored {
            snapshot: Some(state),
            edits,
            stamp: self.head.map(Arc::from),
        })
    }

    fn document(self) -> Result<Option<String>, MetadataStoreError> {
        // Preserve incomplete or future documents for inspection by the host.
        if self.parts.is_empty() && !self.head.as_deref().is_some_and(|v| v.starts_with(PREFIX)) {
            return Ok(self.head);
        }
        self.into_stored()?
            .snapshot
            .map(|state| serde_json::to_string(&state))
            .transpose()
            .map_err(|e| MetadataStoreError::Decode(e.to_string()))
    }
}

fn load(store: &SqliteMetadataStore) -> Result<Read, MetadataStoreError> {
    let _fence = store.operation_fence()?;
    let conn = store.lock_conn()?;
    let tx = conn.unchecked_transaction().map_err(sqlite)?;
    let read = Read::from_transaction(&tx)?;
    tx.commit().map_err(sqlite)?;
    Ok(read)
}

pub(super) fn document(store: &SqliteMetadataStore) -> Result<Option<String>, MetadataStoreError> {
    load(store)?.document()
}

pub(super) enum Expected<'a> {
    Any,
    Exact(Option<&'a str>),
}

/// Host import, deletion, or whole-document compare and exchange. All
/// three supersede any active incremental writer, even for the same body.
pub(super) fn replace(
    store: &SqliteMetadataStore,
    expected: Expected<'_>,
    replacement: Option<&str>,
) -> Result<bool, MetadataStoreError> {
    if replacement.is_some_and(|r| r.starts_with(PREFIX)) {
        return Err(MetadataStoreError::Decode(
            "expected an approval snapshot".into(),
        ));
    }
    let _fence = store.operation_fence()?;
    let mut conn = store.lock_conn()?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite)?;
    if let Expected::Exact(current) = expected
        && Read::from_transaction(&tx)?.document()?.as_deref() != current
    {
        return Ok(false);
    }
    tx.execute(DELETE_PARTS, []).map_err(sqlite)?;
    match replacement {
        Some(doc) => tx.execute(UPSERT, params![head_key(), doc]),
        None => tx.execute(ERASE, [head_key()]),
    }
    .map_err(sqlite)?;
    tx.commit().map_err(sqlite)?;
    Ok(true)
}

/// Opaque backend for the stock SQLite metadata store. Other stores
/// continue to use conditional replacement of the entire document.
#[doc(hidden)]
pub struct ApprovalRowWriter(pub(super) Arc<SqliteMetadataStore>);

impl ApprovalRowWriter {
    pub(crate) async fn stored(&self) -> Result<Stored, MetadataStoreError> {
        let store = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || load(&store)?.into_stored())
            .await
            .map_err(|err| MetadataStoreError::Io(format!("approval reader stopped: {err}")))?
    }

    pub(crate) async fn write(
        &self,
        expected: Option<Arc<str>>,
        delta: Delta,
    ) -> Result<Option<Arc<str>>, MetadataStoreError> {
        let store = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || {
            // Finish encoding before taking the connection or the SQLite write lock.
            let patch = delta
                .encode()
                .map_err(|e| MetadataStoreError::Decode(e.to_string()))?;
            commit(&store, expected.as_deref(), patch)
        })
        .await
        .map_err(|err| MetadataStoreError::Io(format!("approval writer stopped: {err}")))?
    }
}

fn commit(
    store: &SqliteMetadataStore,
    expected: Option<&str>,
    patch: Patch,
) -> Result<Option<Arc<str>>, MetadataStoreError> {
    let _fence = store.operation_fence()?;
    let mut conn = store.lock_conn()?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite)?;
    let current: Option<String> = tx
        .query_row(SELECT_HEAD, [head_key()], |row| row.get(0))
        .optional()
        .map_err(sqlite)?;
    if current.as_deref() != expected {
        return Ok(None);
    }
    if patch.replace {
        tx.execute(DELETE_PARTS, []).map_err(sqlite)?;
    }
    {
        let mut put = tx.prepare_cached(UPSERT).map_err(sqlite)?;
        let mut delete = tx.prepare_cached(ERASE).map_err(sqlite)?;
        for (part, value) in patch.entries {
            let key = format!("approval_rows/{part}");
            match value {
                Some(row) => put.execute(params![key, row]),
                None => delete.execute([key]),
            }
            .map_err(sqlite)?;
        }
        put.execute(params![head_key(), &patch.head])
            .map_err(sqlite)?;
    }
    tx.commit().map_err(sqlite)?;
    Ok(Some(Arc::from(patch.head)))
}
