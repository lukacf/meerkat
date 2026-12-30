//! Mechanical custody for the files feature. Generated columns are indexes
//! over the one saved snapshot, rebuilt by SQLite on every write. They never
//! have an independent update path. Old revision keys remain after removal.
//! Chunk rowids stay internal and are used only in the same read transaction.

use meerkat_sqlite::{
    ConnectionProfile, Migration, OpenOptions, OperationGuard, SchemaDomain, SchemaObject,
    SchemaObjectKind, SqliteStoreError,
};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::{
    Connection, FileRevision, FileStore, FileUsage, Finalization, PrincipalRef, Result,
    StorageError, StoredVersion, Transaction, Transfer, UploadPhase,
    policy::{Observation, Reservations, SourcePresence},
};

const DOMAIN: SchemaDomain = SchemaDomain {
    name: "shared-files",
    migrations: &[Migration {
        version: 1,
        name: "file-transfer-snapshots",
        apply: initialize,
    }],
    initialize_current: initialize,
    allowed_existing_versions: &[1],
    bridge_recoverable_versions: &[],
    released_predecessors: &[],
    owned_objects: &[
        SchemaObject {
            kind: SchemaObjectKind::Table,
            name: "file_uploads",
        },
        SchemaObject {
            kind: SchemaObjectKind::Table,
            name: "file_chunks",
        },
        SchemaObject {
            kind: SchemaObjectKind::Table,
            name: "file_derivations",
        },
        SchemaObject {
            kind: SchemaObjectKind::Index,
            name: "file_deadlines",
        },
    ],
    retired_objects: &[],
};

fn initialize(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE file_uploads(
           realm TEXT NOT NULL,
           snapshot TEXT NOT NULL CHECK(json_valid(snapshot)),
           upload_id TEXT AS (json_extract(snapshot,'$.upload.upload_id')) NOT NULL UNIQUE,
           owner TEXT AS (json_extract(snapshot,'$.owner')) NOT NULL,
           operation TEXT AS (json_extract(snapshot,'$.intent.operation_id')) NOT NULL,
           phase TEXT AS (json_extract(snapshot,'$.phase')) NOT NULL,
           declared INTEGER AS (json_extract(snapshot,'$.intent.size_bytes')) NOT NULL,
           received INTEGER AS (json_extract(snapshot,'$.upload.offset')) NOT NULL,
           deadline INTEGER AS (json_extract(snapshot,'$.deadline_ms')),
           artifact TEXT AS (json_extract(snapshot,'$.publication.file.artifact_id')),
           revision INTEGER AS (json_extract(snapshot,'$.publication.file.revision')),
           UNIQUE(realm,owner,operation),
           UNIQUE(realm,artifact,revision)
         ) STRICT;
         CREATE INDEX file_deadlines ON file_uploads(realm,deadline) WHERE deadline IS NOT NULL;
         CREATE TABLE file_derivations(
           realm TEXT NOT NULL,
           source TEXT NOT NULL,
           source_revision INTEGER NOT NULL,
           artifact TEXT NOT NULL,
           revision INTEGER NOT NULL,
           PRIMARY KEY(realm, source, source_revision, artifact, revision),
           FOREIGN KEY(realm,artifact,revision) REFERENCES file_uploads(realm,artifact,revision)
         ) STRICT, WITHOUT ROWID;
         CREATE TABLE file_chunks(
           upload_id TEXT NOT NULL REFERENCES file_uploads(upload_id),
           start INTEGER NOT NULL CHECK(start>=0),
           data BLOB NOT NULL CHECK(length(data)>0),
           UNIQUE(upload_id,start)
         ) STRICT;",
    )
}

impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> Self {
        SqliteStoreError::from(error).into()
    }
}

impl From<SqliteStoreError> for StorageError {
    fn from(_: SqliteStoreError) -> Self {
        Self::Unavailable
    }
}

fn json<T: serde::Serialize>(item: &T) -> Result<String> {
    serde_json::to_string(item).map_err(|_| StorageError::Unavailable)
}

fn decode(snapshot: &str) -> Result<Transfer> {
    let row: Transfer = serde_json::from_str(snapshot).map_err(|_| StorageError::Unavailable)?;
    row.validate_snapshot()?;
    Ok(row)
}

fn phase(value: UploadPhase) -> Result<String> {
    serde_json::from_str(&json(&value)?).map_err(|_| StorageError::Unavailable)
}

/// Reverse links are only a discovery index. They have the lifetime of
/// the immutable revision key. Authorizing a result always reads its actual
/// source set from the publication snapshot, never from this index.
pub(super) fn index_sources(tx: &Transaction<'_>, result: &StoredVersion) -> Result<()> {
    for source in &result.sources {
        tx.execute(
            "INSERT INTO file_derivations(realm,source,source_revision,artifact,revision)
                   VALUES (?1,?2,?3,?4,?5) ON CONFLICT DO NOTHING",
            params![
                result.file.realm.as_str(),
                source.artifact_id.as_str(),
                source.revision.get(),
                result.file.artifact_id.as_str(),
                result.file.revision.get()
            ],
        )?;
    }
    Ok(())
}

pub(super) fn insert_chunk(
    tx: &Transaction<'_>,
    id: &str,
    offset: u64,
    bytes: &[u8],
) -> Result<()> {
    tx.execute(
        "INSERT INTO file_chunks(upload_id,start,data) VALUES(?1,?2,?3)",
        params![id, offset, bytes],
    )?;
    Ok(())
}

impl FileStore {
    pub(super) fn connection<T>(
        &self,
        operation: impl FnOnce(&mut Connection) -> Result<T>,
    ) -> Result<T> {
        let _guard = OperationGuard::for_database(&self.path)?;
        let mut conn = meerkat_sqlite::open_with(
            &self.path,
            ConnectionProfile::PRIMARY,
            OpenOptions {
                schema_preflight: &[&DOMAIN],
                ..OpenOptions::default()
            },
        )?;
        meerkat_sqlite::apply_domain_migrations(&mut conn, &DOMAIN)?;
        operation(&mut conn)
    }

    pub(super) fn write<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        self.connection(|conn| {
            let tx = meerkat_sqlite::begin_immediate(conn)?;
            let value = operation(&tx)?;
            tx.commit()?;
            Ok(value)
        })
    }

    pub(super) fn save(&self, tx: &Transaction<'_>, transfer: &Transfer) -> Result<()> {
        let n = tx.execute(
            "INSERT INTO file_uploads(realm,snapshot) VALUES(?1,?2)
             ON CONFLICT(upload_id) DO UPDATE SET snapshot=excluded.snapshot
             WHERE realm=excluded.realm AND owner=excluded.owner AND operation=excluded.operation",
            params![self.realm.as_str(), json(transfer)?],
        )?;
        if n != 1 {
            return Err(StorageError::Conflict);
        }
        Ok(())
    }

    pub(super) fn operation(
        &self,
        conn: &Connection,
        owner: &PrincipalRef,
        operation_id: &str,
    ) -> Result<Option<Transfer>> {
        let snapshot: Option<String> = conn
            .query_row(
                "SELECT snapshot FROM file_uploads WHERE realm=?1 AND owner=?2 AND operation=?3",
                params![self.realm.as_str(), json(owner)?, operation_id],
                |row| row.get(0),
            )
            .optional()?;
        snapshot.as_deref().map(decode).transpose()
    }

    pub(super) fn load(
        &self,
        conn: &Connection,
        owner: &PrincipalRef,
        upload_id: &str,
    ) -> Result<Transfer> {
        let snapshot: String = conn
            .query_row(
                "SELECT snapshot FROM file_uploads WHERE realm=?1 AND owner=?2 AND upload_id=?3",
                params![self.realm.as_str(), json(owner)?, upload_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StorageError::NotFound)?;
        decode(&snapshot)
    }

    pub(super) fn lookup(&self, conn: &Connection, file: &FileRevision) -> Result<Transfer> {
        if file.realm != self.realm {
            return Err(StorageError::NotFound);
        }
        if file.revision.get() > super::MAX_WIRE_INT {
            return Err(StorageError::InvalidRequest);
        }
        let snapshot: String = conn
            .query_row(
                "SELECT snapshot FROM file_uploads WHERE realm=?1 AND artifact=?2 AND revision=?3",
                params![
                    self.realm.as_str(),
                    file.artifact_id.as_str(),
                    file.revision.get()
                ],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StorageError::NotFound)?;
        decode(&snapshot)
    }

    pub(crate) fn operation_id(&self, file: &FileRevision) -> Result<String> {
        self.connection(|conn| Ok(self.lookup(conn, file)?.intent.operation_id))
    }

    pub(super) fn current_head(
        &self,
        conn: &Connection,
        expected: Option<&FileRevision>,
    ) -> Result<Option<Transfer>> {
        let Some(file) = expected else {
            return Ok(None);
        };
        let snapshot: Option<String> = conn.query_row(
            "SELECT snapshot FROM file_uploads WHERE realm=?1 AND artifact=?2 ORDER BY revision DESC LIMIT 1",
            params![self.realm.as_str(),file.artifact_id.as_str()],
            |row| row.get(0),
        ).optional()?;
        snapshot.as_deref().map(decode).transpose()
    }

    /// The complete ancestry must still exist under this same writer
    /// transaction. A newer source can never substitute for a missing one.
    pub(super) fn source_presence(
        &self,
        tx: &Transaction<'_>,
        sources: &[FileRevision],
        now_ms: u64,
    ) -> Result<SourcePresence> {
        let mut pending = sources.to_vec();
        let mut visited = std::collections::BTreeSet::new();
        while let Some(file) = pending.pop() {
            if visited.contains(&file) {
                continue;
            }
            let source = self.lookup(tx, &file).and_then(|r| r.visible(now_ms));
            match source {
                Ok(record) => pending.extend(record.sources),
                Err(StorageError::NotFound) => return Ok(SourcePresence::Missing),
                Err(err) => return Err(err),
            }
            visited.insert(file);
        }
        Ok(SourcePresence::Complete)
    }

    pub(super) fn reservations(
        &self,
        tx: &Transaction<'_>,
        owner: &PrincipalRef,
    ) -> Result<Reservations> {
        // A single writer transaction covers both this exact-set read and
        // the new reservation. Never consult advisory usage for admission.
        // Group *all* phases so a newer or malformed one cannot disappear
        // from the census and be counted as free space.
        let mut query = tx.prepare(
            "SELECT phase,coalesce(sum(declared) FILTER(WHERE owner=?2),0),sum(declared)
             FROM file_uploads WHERE realm=?1 GROUP BY phase",
        )?;
        let mut rows = query.query(params![self.realm.as_str(), json(owner)?])?;
        let mut used = Reservations { owner: 0, total: 0 };
        while let Some(row) = rows.next()? {
            let phase: UploadPhase = serde_json::from_value(serde_json::Value::String(row.get(0)?))
                .map_err(|_| StorageError::Unavailable)?;
            used.account(phase, row.get(1)?, row.get(2)?)?;
        }
        Ok(used)
    }

    pub(crate) fn usage(&self, owner: &PrincipalRef, now_ms: u64) -> Result<FileUsage> {
        // This provider keeps a physical copy per upload. Physical bytes are
        // payload bytes including staging, excluding database/page overhead.
        self.connection(|conn| Ok(conn.query_row(
            "SELECT coalesce(sum(received) FILTER(WHERE phase=?4 AND (deadline IS NULL OR deadline>?3)),0),
                    coalesce(sum(received),0),
                    coalesce(sum(received) FILTER(WHERE phase IN (?5,?6) AND deadline>?3),0),
                    coalesce(sum(received) FILTER(WHERE deadline<=?3),0)
             FROM file_uploads WHERE realm=?1 AND owner=?2 AND phase IN (?4,?5,?6)",
            params![self.realm.as_str(), json(owner)?, now_ms, phase(UploadPhase::Committed)?,phase(UploadPhase::Staging)?,phase(UploadPhase::Verifying)?],
            |row| Ok(FileUsage{logical_bytes: row.get(0)?, physical_bytes: row.get(1)?, pending_bytes: row.get(2)?, reclaimable_bytes: row.get(3)?}),
        )?))
    }

    pub(super) fn discard_chunks(&self, tx: &Transaction<'_>, transfer: &Transfer) -> Result<()> {
        tx.execute(
            "DELETE FROM file_chunks WHERE upload_id=?1 AND upload_id IN
                     (SELECT upload_id FROM file_uploads WHERE realm=?2 AND upload_id=?1)",
            params![transfer.upload.upload_id, self.realm.as_str()],
        )?;
        Ok(())
    }

    pub(super) fn expire_in(&self, tx: &Transaction<'_>, now_ms: u64) -> Result<usize> {
        let mut count = 0;
        loop {
            let snapshot: Option<String> = tx
                .query_row(
                    "SELECT snapshot FROM file_uploads WHERE realm=?1 AND deadline<=?2 LIMIT 1",
                    params![self.realm.as_str(), now_ms],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(snapshot) = snapshot else {
                return Ok(count);
            };
            let mut record = decode(&snapshot)?;
            record.expire(now_ms)?;
            self.discard_chunks(tx, &record)?;
            self.save(tx, &record)?;
            count += 1;
        }
    }

    pub(crate) fn list(
        &self,
        after: Option<&FileRevision>,
        limit: usize,
        now_ms: u64,
    ) -> Result<Vec<StoredVersion>> {
        self.page(None, after, limit, now_ms)
    }

    pub(crate) fn children(
        &self,
        source: &FileRevision,
        after: Option<&FileRevision>,
        limit: usize,
        now_ms: u64,
    ) -> Result<Vec<StoredVersion>> {
        self.page(Some(source), after, limit, now_ms)
    }

    fn page(
        &self,
        source: Option<&FileRevision>,
        after: Option<&FileRevision>,
        limit: usize,
        now_ms: u64,
    ) -> Result<Vec<StoredVersion>> {
        if after
            .iter()
            .chain(source.iter())
            .any(|f| f.realm != self.realm)
        {
            return Err(StorageError::NotFound);
        }
        if after
            .iter()
            .chain(source.iter())
            .any(|f| f.revision.get() > super::MAX_WIRE_INT)
        {
            return Err(StorageError::InvalidRequest);
        }
        let (artifact, revision) = after.map_or(("", 0), |file| {
            (file.artifact_id.as_str(), file.revision.get())
        });
        self.connection(|conn| {
            let committed = phase(UploadPhase::Committed)?;
            let mut query = conn.prepare(if source.is_some() {
                "SELECT u.snapshot FROM file_derivations d
                 JOIN file_uploads u USING(realm,artifact,revision)
                 WHERE d.realm=?1 AND u.phase=?2 AND (u.deadline IS NULL OR u.deadline>?3)
                 AND (d.artifact,d.revision)>(?4,?5) AND d.source=?7 AND d.source_revision=?8
                 ORDER BY d.artifact,d.revision LIMIT ?6"
            } else {
                "SELECT snapshot FROM file_uploads
                 WHERE realm=?1 AND phase=?2 AND (deadline IS NULL OR deadline>?3)
                 AND (artifact,revision)>(?4,?5) ORDER BY artifact,revision LIMIT ?6"
            })?;
            let mut rows = if let Some(input) = source {
                query.query(params![
                    self.realm.as_str(),
                    committed,
                    now_ms,
                    artifact,
                    revision,
                    limit,
                    input.artifact_id.as_str(),
                    input.revision.get()
                ])?
            } else {
                query.query(params![
                    self.realm.as_str(),
                    committed,
                    now_ms,
                    artifact,
                    revision,
                    limit
                ])?
            };
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let result = decode(
                    row.get_ref(0)?
                        .as_str()
                        .map_err(|_| StorageError::Unavailable)?,
                )?
                .visible(now_ms)?;
                if source.is_some_and(|file| !result.sources.contains(file)) {
                    return Err(StorageError::Unavailable);
                }
                out.push(result);
            }
            Ok(out)
        })
    }

    pub(super) fn observe_bytes(
        &self,
        owner: &PrincipalRef,
        upload_id: &str,
        request: Finalization<'_>,
        now_ms: u64,
    ) -> Result<Observation> {
        self.connection(|conn| {
            let tx = conn.transaction()?;
            let mut record = self.load(&tx, owner, upload_id)?;
            record.verify(request, now_ms)?;
            let mut query =
                tx.prepare("SELECT start,data FROM file_chunks WHERE upload_id=?1 ORDER BY start")?;
            let mut rows = query.query([upload_id])?;
            let mut hash = Sha256::new();
            let mut offset = 0_u64;
            while let Some(row) = rows.next()? {
                if row.get::<_, u64>(0)? != offset {
                    return Err(StorageError::Integrity);
                }
                let data = row
                    .get_ref(1)?
                    .as_blob()
                    .map_err(|_| StorageError::Unavailable)?;
                hash.update(data);
                offset = offset
                    .checked_add(data.len() as u64)
                    .ok_or(StorageError::Integrity)?;
            }
            Ok(Observation {
                upload: record.upload,
                size_bytes: offset,
                sha256: format!("{:x}", hash.finalize()),
            })
        })
    }

    /// One read-only snapshot covers the receipt and every physical read.
    /// The index locates each containing chunk. SQLite's incremental blob
    /// reader transfers exactly the slice requested, even at chunk boundaries.
    pub(crate) fn read_range(
        &self,
        file: &FileRevision,
        offset: u64,
        length: u64,
        now_ms: u64,
    ) -> Result<Vec<u8>> {
        self.connection(|conn| {
            let tx = conn.transaction()?;
            let record = self.lookup(&tx, file)?;
            let version = record.visible(now_ms)?;
            if length == 0 || length > self.limits.max_chunk_bytes
                || offset.checked_add(length).is_none_or(|end| end > version.size_bytes) {
                return Err(StorageError::InvalidRange);
            }
            let mut out = vec![0;usize::try_from(length).map_err(|_| StorageError::InvalidRange)?];
            let mut query = tx.prepare(
                "SELECT rowid,start FROM file_chunks WHERE upload_id=?1 AND start<=?2 ORDER BY start DESC LIMIT 1"
            )?;
            let mut cursor = 0;
            while cursor < out.len() {
                let position = offset + cursor as u64;
                let (rowid,start):(i64,u64) = query.query_row(params![record.upload.upload_id,position],
                    |row| Ok((row.get(0)?,row.get(1)?))).optional()?.ok_or(StorageError::Integrity)?;
                let blob = tx.blob_open("main","file_chunks","data",rowid,true)?;
                let skip = usize::try_from(position - start).map_err(|_| StorageError::Integrity)?;
                let count = blob.len().saturating_sub(skip).min(out.len()-cursor);
                if count == 0 {
                    return Err(StorageError::Integrity);
                }
                blob.read_at_exact(&mut out[cursor..cursor+count],skip)?;
                #[cfg(test)]
                self.read_bytes.fetch_add(count as u64, std::sync::atomic::Ordering::Relaxed);
                cursor += count;
            }
            Ok(out)
        })
    }
}
