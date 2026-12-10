//! HnswMemoryStore — HNSW-backed semantic memory store.
//!
//! Uses `hnsw_rs` for approximate nearest-neighbor search and SQLite for
//! metadata persistence. Embeddings use a simple bag-of-words TF approach
//! with cosine distance — upgrade to a proper embedding model for production.
//!
//! Index stored at `.rkat/memory/`.

use async_trait::async_trait;
use hnsw_rs::prelude::{DistCosine, Hnsw};
use meerkat_core::memory::{
    CompactionProjectionId, CompactionProjectionPersistence, CompactionStageReceipt,
    CompactionStageReconcileReceipt, EmbeddingModel, HnswParams, MemoryEnumerationPage,
    MemoryEnumerationRequest, MemoryIndexBatch, MemoryIndexReceipt, MemoryMetadata, MemoryOwner,
    MemoryRankingPolicy, MemoryRecord, MemoryResult, MemoryScopeDropReceipt, MemorySearchScope,
    MemoryStore, MemoryStoreError,
};
use meerkat_core::types::MemoryIndexableContent;
use meerkat_core::types::SessionId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;

/// Base durable shape shared with pre-`session_id` binaries; the idempotent
/// ledger migration 0002 upgrades it in place on open.
const CREATE_MEMORY_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS memory_metadata (
    point_id INTEGER PRIMARY KEY,
    metadata_json BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS memory_text (
    point_id INTEGER PRIMARY KEY,
    content BLOB NOT NULL
)";

/// Covering index for the `session_id` projection column: every per-scope SQL
/// operation (lazy scope load, enumerate, drop) filters on it.
const CREATE_MEMORY_SESSION_INDEX_SQL: &str =
    "CREATE INDEX IF NOT EXISTS idx_memory_metadata_session_id ON memory_metadata (session_id)";

/// Durable point-ID allocator: a single-row high-water counter. IDs are
/// allocated transactionally with the row writes and never reused (dropping a
/// scope does not return its IDs), so stale live indexes surface as typed
/// [`MemoryStoreError::IndexDivergence`] instead of silently rebinding a
/// recycled ID.
const CREATE_MEMORY_ALLOCATOR_SCHEMA_SQL: &str = "CREATE TABLE IF NOT EXISTS memory_allocator (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    high_water INTEGER NOT NULL
)";

/// Seed the allocator once from the existing rows (`MAX(point_id) + 1`, or 0
/// for an empty store); a no-op when the allocator row already exists.
const SEED_MEMORY_ALLOCATOR_SQL: &str = "INSERT INTO memory_allocator (id, high_water) \
     SELECT 0, COALESCE((SELECT MAX(point_id) + 1 FROM memory_metadata), 0) \
     WHERE NOT EXISTS (SELECT 1 FROM memory_allocator WHERE id = 0)";

/// Invisible durable compaction batches. `state = 'staged'` rows are never
/// consulted by search/enumeration; finalization moves their entries into the
/// ordinary memory tables and flips the state in one SQLite transaction.
const CREATE_COMPACTION_STAGE_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS memory_compaction_stage (
    session_id TEXT NOT NULL,
    parent_revision TEXT NOT NULL,
    revision TEXT NOT NULL,
    commit_fingerprint TEXT NOT NULL,
    entries_json BLOB NOT NULL,
    payload_digest BLOB NOT NULL,
    indexed_entries INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('staged', 'finalized')),
    PRIMARY KEY (session_id, parent_revision, revision, commit_fingerprint)
);
CREATE INDEX IF NOT EXISTS idx_memory_compaction_stage_session
    ON memory_compaction_stage (session_id, state);
CREATE TABLE IF NOT EXISTS memory_scope_tombstone (
    session_id TEXT PRIMARY KEY,
    drop_generation INTEGER NOT NULL CHECK (drop_generation > 0)
)";

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct DurableCompactionStageEntry {
    content: String,
    metadata: MemoryMetadata,
}

#[derive(serde::Serialize)]
struct DurableCompactionStageDigestEntry<'a> {
    content: &'a str,
    session_id: &'a SessionId,
    source: &'a meerkat_core::memory::MemorySource,
}

fn compaction_stage_payload_digest(
    entries: &[DurableCompactionStageEntry],
) -> Result<Vec<u8>, MemoryStoreError> {
    // `indexed_at` is publication metadata, not semantic identity. A dropped
    // stage await can leave the first insertion durable while the Agent later
    // retries the same content-derived transcript rewrite with a newly minted
    // commit timestamp. Excluding that volatile field makes the retry exact
    // and idempotent while the first durable stage retains its timestamp.
    let canonical = entries
        .iter()
        .map(|entry| DurableCompactionStageDigestEntry {
            content: &entry.content,
            session_id: &entry.metadata.session_id,
            source: &entry.metadata.source,
        })
        .collect::<Vec<_>>();
    let bytes = serde_json::to_vec(&canonical)
        .map_err(|error| MemoryStoreError::Embedding(error.to_string()))?;
    Ok(Sha256::digest(bytes).to_vec())
}

/// Whether the canonical session scope has been durably deleted.
///
/// A tombstone is permanent because session identity is never reused. Every
/// publisher checks it inside the same SQLite write transaction as its rows,
/// making scope deletion win regardless of process restart or cross-instance
/// interleaving.
fn scope_is_tombstoned(
    conn: &Connection,
    session_id: &SessionId,
) -> Result<bool, MemoryStoreError> {
    conn.query_row(
        "SELECT 1 FROM memory_scope_tombstone WHERE session_id = ?1",
        params![session_id.to_string()],
        |_| Ok(()),
    )
    .optional()
    .map(|row| row.is_some())
    .map_err(|error| MemoryStoreError::Storage(error.to_string()))
}

/// Default vocabulary dimension for the bag-of-words embedding model.
const DEFAULT_VOCAB_DIM: usize = 4096;

/// Minimum max-elements hint for an allocated HNSW index.
const MIN_INDEX_ELEMENTS_HINT: usize = 1;

/// Default semantic-memory ranking policy: hash-based bag-of-words embeddings
/// with the baseline HNSW parameters.
pub fn default_ranking_policy() -> MemoryRankingPolicy {
    MemoryRankingPolicy::new(
        Arc::new(BagOfWordsEmbeddingModel::new(DEFAULT_VOCAB_DIM)),
        HnswParams::default(),
    )
}

/// Simple bag-of-words embedding model using hash-based dimensionality
/// reduction.
///
/// Each word is hashed to a bucket in `[0, vocab_dim)` and its presence
/// increments that dimension; the vector is then L2-normalized for cosine
/// distance compatibility.
///
/// This is a baseline. For production quality, substitute a proper embedding
/// model (e.g., sentence-transformers via ONNX runtime) by injecting a
/// different [`MemoryRankingPolicy`].
pub struct BagOfWordsEmbeddingModel {
    vocab_dim: usize,
}

impl BagOfWordsEmbeddingModel {
    pub fn new(vocab_dim: usize) -> Self {
        Self { vocab_dim }
    }
}

impl EmbeddingModel for BagOfWordsEmbeddingModel {
    fn dimension(&self) -> usize {
        self.vocab_dim
    }

    fn embed(&self, text: &str) -> Vec<f32> {
        let mut vec = vec![0.0f32; self.vocab_dim];
        for word in text.split_whitespace() {
            let hash = word.bytes().fold(0usize, |acc, b| {
                acc.wrapping_mul(31)
                    .wrapping_add(b.to_ascii_lowercase() as usize)
            }) % self.vocab_dim;
            vec[hash] += 1.0;
        }

        let norm: f32 = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for x in &mut vec {
                *x /= norm;
            }
        }

        vec
    }
}

/// The memory store's schema domain in the per-file migration ledger.
///
/// Version 2 is the released 0.8.10 floor and the current catalog. Version 3
/// is data-only: it purges rows whose text is empty or whitespace-only, which
/// earlier releases indexed and which matched every query. The historical v1
/// step remains only as an ingredient of the direct current initializer; a
/// ledger-v1 or unledgered owned schema is refused.
pub const MEMORY_DOMAIN: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
    name: "memory",
    migrations: &[
        meerkat_sqlite::Migration {
            version: 1,
            name: "base-schema",
            apply: migration_0001_memory_schema,
        },
        meerkat_sqlite::Migration {
            version: 2,
            name: "scoped-projection-and-staging",
            apply: migration_0002_scoped_projection,
        },
        meerkat_sqlite::Migration {
            version: 3,
            name: "purge-empty-text",
            apply: migration_0003_purge_empty_text,
        },
    ],
    initialize_current: initialize_current_memory_schema,
    allowed_existing_versions: &[2, 3],
    bridge_recoverable_versions: &[1],
    released_predecessors: &[meerkat_sqlite::SchemaPredecessor {
        version: 2,
        verify: verify_released_v2_memory_schema,
    }],
    owned_objects: &[
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "memory_metadata",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "memory_text",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_memory_metadata_session_id",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "memory_allocator",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "memory_compaction_stage",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_memory_compaction_stage_session",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "memory_scope_tombstone",
        },
    ],
    retired_objects: &[],
};

fn initialize_current_memory_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    // Version 3 changes data only, so a fresh database is already current.
    migration_0001_memory_schema(tx)?;
    migration_0002_scoped_projection(tx)
}

/// Owned objects of the released v2 memory schema (0.8.10 through 0.8.50).
/// Version 3 adds no objects, so this equals the current catalog.
const RELEASED_V2_MEMORY_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "memory_metadata",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "memory_text",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_memory_metadata_session_id",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "memory_allocator",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "memory_compaction_stage",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_memory_compaction_stage_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "memory_scope_tombstone",
    },
];

fn build_released_v2_memory_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_memory_schema(tx)?;
    migration_0002_scoped_projection(tx)
}

fn verify_released_v2_memory_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &MEMORY_DOMAIN,
        RELEASED_V2_MEMORY_OBJECTS,
        build_released_v2_memory_schema,
    )
}

fn migration_0001_memory_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(CREATE_MEMORY_SCHEMA_SQL)
}

/// Whether durable memory text has nothing to match: empty or whitespace-only.
fn is_empty_memory_text(text: &str) -> bool {
    text.trim().is_empty()
}

/// Purge the empty-text rows earlier releases indexed (one per compacted
/// message whose text projection was empty, such as a tool-call-only
/// assistant turn). Their embeddings are zero vectors, which cosine distance
/// scores as a perfect match for every query, so they crowded real hits out of
/// the top-k. Undecodable text is left for the typed corruption fault.
///
/// Staged (not yet finalized) compaction batches are rewritten without their
/// empty entries, with the payload digest and entry count recomputed, so a
/// retried stage of the same rewrite still compares equal.
fn migration_0003_purge_empty_text(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    let empty_points = {
        let mut stmt = tx.prepare("SELECT point_id, content FROM memory_text")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        let mut empty = Vec::new();
        for row in rows {
            let (point_id, bytes) = row?;
            if std::str::from_utf8(&bytes).is_ok_and(is_empty_memory_text) {
                empty.push(point_id);
            }
        }
        empty
    };
    for point_id in empty_points {
        tx.execute(
            "DELETE FROM memory_text WHERE point_id = ?1",
            params![point_id],
        )?;
        tx.execute(
            "DELETE FROM memory_metadata WHERE point_id = ?1",
            params![point_id],
        )?;
    }

    let staged = {
        let mut stmt = tx.prepare(
            "SELECT session_id, parent_revision, revision, commit_fingerprint, entries_json \
             FROM memory_compaction_stage WHERE state = 'staged'",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Vec<u8>>(4)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (session_id, parent_revision, revision, commit_fingerprint, entries_json) in staged {
        // An undecodable stage is left as is; finalizing it already fails
        // typed.
        let Ok(entries) = serde_json::from_slice::<Vec<DurableCompactionStageEntry>>(&entries_json)
        else {
            continue;
        };
        let before = entries.len();
        let entries = entries
            .into_iter()
            .filter(|entry| !is_empty_memory_text(&entry.content))
            .collect::<Vec<_>>();
        if entries.len() == before {
            continue;
        }
        let to_sql_error = |error: String| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(error)))
        };
        let entries_json =
            serde_json::to_vec(&entries).map_err(|error| to_sql_error(error.to_string()))?;
        let payload_digest = compaction_stage_payload_digest(&entries)
            .map_err(|error| to_sql_error(error.to_string()))?;
        let indexed_entries =
            i64::try_from(entries.len()).map_err(|error| to_sql_error(error.to_string()))?;
        tx.execute(
            "UPDATE memory_compaction_stage \
             SET entries_json = ?5, payload_digest = ?6, indexed_entries = ?7 \
             WHERE session_id = ?1 AND parent_revision = ?2 AND revision = ?3 \
               AND commit_fingerprint = ?4 AND state = 'staged'",
            params![
                session_id,
                parent_revision,
                revision,
                commit_fingerprint,
                entries_json,
                payload_digest,
                indexed_entries,
            ],
        )?;
    }
    Ok(())
}

fn migration_0002_scoped_projection(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    let has_session_id = {
        let mut stmt = tx.prepare("PRAGMA table_info(memory_metadata)")?;
        let column_names = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        column_names.iter().any(|name| name == "session_id")
    };
    if !has_session_id {
        tx.execute("ALTER TABLE memory_metadata ADD COLUMN session_id TEXT", [])?;
    }
    tx.execute(CREATE_MEMORY_SESSION_INDEX_SQL, [])?;
    tx.execute(CREATE_MEMORY_ALLOCATOR_SCHEMA_SQL, [])?;
    tx.execute(SEED_MEMORY_ALLOCATOR_SQL, [])?;
    tx.execute_batch(CREATE_COMPACTION_STAGE_SCHEMA_SQL)?;
    Ok(())
}

/// Per-operation connection: fence guard lives exactly as long as the
/// connection it admits.
struct MemoryConn {
    conn: Connection,
    _guard: meerkat_sqlite::OperationGuard,
}

impl std::ops::Deref for MemoryConn {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl std::ops::DerefMut for MemoryConn {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

fn open_connection(path: &Path) -> Result<MemoryConn, MemoryStoreError> {
    let guard = meerkat_sqlite::OperationGuard::for_database(path)
        .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
    let mut conn = meerkat_sqlite::open_with(
        path,
        meerkat_sqlite::ConnectionProfile::PRIMARY,
        meerkat_sqlite::OpenOptions {
            // Schema-eligibility refusal precedes the Primary profile's WAL
            // conversion.
            schema_preflight: &[&MEMORY_DOMAIN],
            ..meerkat_sqlite::OpenOptions::default()
        },
    )
    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
    meerkat_sqlite::apply_domain_migrations(&mut conn, &MEMORY_DOMAIN)
        .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
    Ok(MemoryConn {
        conn,
        _guard: guard,
    })
}

/// The heals of this process in one database file: a count that moves when
/// [`backfill_null_session_ids`] gives a row of an old binary its projection
/// cell, shared by every store this process has open on the file.
///
/// A live index records the count it was built at, and a publisher takes the
/// index as current only while the count stands there. A row an old binary
/// wrote can stand under an ID that a row of the index's scope held before
/// it left; once healed, such a row gives the scope the count and the
/// highest ID the index holds ([`ScopeRowStamp`]) and leaves no NULL cell
/// for a publisher to find ([`store_holds_legacy_row`]). The heal is the one
/// moment at which such a row can be told from any other, so the heal is
/// what the index is judged by.
///
/// Nothing is stored: the count lives in this process, so it knows the
/// heals of this process only. It is read and moved without any lock of a
/// store; the registry's own lock is held for one lookup at a store's open.
/// A file is found there by its canonical path, so two paths that reach one
/// file by a hard link are two files to the count.
#[derive(Clone)]
struct HealGeneration(Arc<std::sync::atomic::AtomicU64>);

/// The live [`HealGeneration`] of each database file a store of this process
/// has open, by the file's canonical path. An entry whose stores are all
/// gone is dropped at the next open.
static HEAL_GENERATIONS: std::sync::OnceLock<
    std::sync::Mutex<HashMap<PathBuf, std::sync::Weak<std::sync::atomic::AtomicU64>>>,
> = std::sync::OnceLock::new();

impl HealGeneration {
    /// The generation of the database file at `db_path`, which exists.
    fn of(db_path: &Path) -> Self {
        let file = std::fs::canonicalize(db_path).unwrap_or_else(|_| db_path.to_path_buf());
        let mut live = HEAL_GENERATIONS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        live.retain(|_, generation| generation.strong_count() > 0);
        if let Some(generation) = live.get(&file).and_then(std::sync::Weak::upgrade) {
            return Self(generation);
        }
        let generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
        live.insert(file, Arc::downgrade(&generation));
        Self(generation)
    }

    fn current(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn advance(&self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Moves a [`HealGeneration`] around the writes of one heal: before the
/// first, and once more when the heal ends, however it ends, if it wrote
/// and its writes were committed one by one. A judgment that falls between
/// a heal's write and its end still finds the generation moved, and a heal
/// that fails part way has moved it for the rows it healed.
struct HealedRows<'a> {
    generation: &'a HealGeneration,
    commits_each_write: bool,
    healed: usize,
}

impl HealedRows<'_> {
    fn before_a_write(&self) {
        if self.healed == 0 {
            self.generation.advance();
        }
    }
}

impl Drop for HealedRows<'_> {
    fn drop(&mut self) {
        if self.healed > 0 && self.commits_each_write {
            self.generation.advance();
        }
    }
}

/// Idempotent NULL `session_id` backfill from the typed durable metadata.
///
/// Old-binary writers INSERT with the original column list and leave the
/// projection column NULL; those rows must never become invisible to scoped
/// SQL, so this heal runs on every open AND before each per-scope SQL
/// operation (lazy scope load, drop, enumerate) — cheap when zero NULL rows
/// remain (a single indexed probe). It runs statement-at-a-time (no
/// transaction of its own) so it composes with the migration's transaction;
/// partial application outside a transaction is safe because the backfill is
/// idempotent and re-run before every scoped read.
///
/// A NULL row whose `metadata_json` does not deserialize is deliberately a
/// store-wide typed fault (it gates every scoped operation): the corrupt row
/// cannot be attributed to any scope, so per-scope poisoning cannot contain
/// it, and skipping or quarantining it would silently serve a store known to
/// hold undecodable durable rows — the same fail-closed posture as
/// [`MemoryStoreError::TextCorruption`].
///
/// Every row healed moves `generation` ([`HealGeneration`]), also when a
/// later row fails the heal: what is healed stays healed. Answers the rows
/// it healed. A caller that heals inside a transaction of its own moves the
/// generation again once that transaction is committed, if any row was
/// healed: until then no other connection sees the heal.
fn backfill_null_session_ids(
    conn: &Connection,
    generation: &HealGeneration,
) -> Result<usize, MemoryStoreError> {
    let mut null_rows = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT point_id, metadata_json FROM memory_metadata WHERE session_id IS NULL")
            .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
        let mapped = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
        for row in mapped {
            null_rows.push(row.map_err(|e| MemoryStoreError::Storage(e.to_string()))?);
        }
    }
    let mut healed = HealedRows {
        generation,
        commits_each_write: conn.is_autocommit(),
        healed: 0,
    };
    for (point_id, metadata_json) in null_rows {
        let metadata: MemoryMetadata = serde_json::from_slice(&metadata_json)
            .map_err(|e| MemoryStoreError::Embedding(e.to_string()))?;
        healed.before_a_write();
        conn.execute(
            "UPDATE memory_metadata SET session_id = ?1 WHERE point_id = ?2",
            params![metadata.session_id.to_string(), point_id],
        )
        .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
        healed.healed += 1;
    }
    Ok(healed.healed)
}

/// Allocate `count` monotonically increasing point IDs from the durable
/// allocator inside the caller's insert transaction.
///
/// The high-water mark never decreases (dropping a scope does not return its
/// IDs), so point IDs are never reused and cross-instance stale live indexes
/// surface as typed [`MemoryStoreError::IndexDivergence`] instead of silently
/// rebinding a recycled ID. The allocation base also self-heals past
/// `MAX(point_id)` so rows written by an old binary's in-memory allocator can
/// never wedge the store on a permanent primary-key collision.
fn allocate_point_ids(tx: &Transaction<'_>, count: usize) -> Result<Vec<i64>, MemoryStoreError> {
    let high_water: i64 = tx
        .query_row(
            "SELECT high_water FROM memory_allocator WHERE id = 0",
            [],
            |row| row.get(0),
        )
        .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
    let max_row: Option<i64> = tx
        .query_row("SELECT MAX(point_id) FROM memory_metadata", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(|e| MemoryStoreError::Storage(e.to_string()))?
        .flatten();
    let row_floor = match max_row {
        Some(max) => max
            .checked_add(1)
            .ok_or(MemoryStoreError::PointIdOverflow)?,
        None => 0,
    };
    let base = high_water.max(row_floor);
    let count = i64::try_from(count).map_err(|_| MemoryStoreError::PointIdOutOfRange)?;
    let next_high = base
        .checked_add(count)
        .ok_or(MemoryStoreError::PointIdOverflow)?;
    tx.execute(
        "UPDATE memory_allocator SET high_water = ?1 WHERE id = 0",
        params![next_high],
    )
    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
    Ok((base..next_high).collect())
}

type MemoryHnswIndex = Hnsw<'static, f32, DistCosine>;

/// The durable rows of one scope, as a live index holds them or as the
/// database holds them: how many `memory_metadata` rows, and the highest
/// point ID among them.
///
/// A publisher adds its rows to a live index, instead of building the index
/// again, only when the index's stamp equals the scope's stamp in the
/// database, read in the publisher's own transaction before it writes. The
/// two are equal exactly when the index holds the scope's rows, by the
/// store's rule that a point ID is issued once ([`allocate_point_ids`]). A
/// row a store added since the index last held them all has an ID above
/// every earlier one, so it moves the highest ID. A row that left, with its
/// whole scope or in the rollback of the batch that wrote it, moves the
/// count, and no row added later brings the count back without moving the
/// highest ID. A row counts whether or not its embedding can match: an
/// unmatchable row has no point in the index and is a row all the same.
///
/// The stamp counts by the projection cell, and the rule binds the writers
/// that take their IDs from the allocator. An old binary does neither: its
/// row has a NULL cell until something heals it, and an ID of its own
/// counting, which can be the ID of a row that left. So a publisher judges
/// by the stamp only in a store that holds no such unhealed row
/// ([`store_holds_legacy_row`]), and only an index that no heal of this
/// process has passed ([`HealGeneration`]); otherwise it does what it did
/// before the stamp existed.
///
/// What is left is a row that another process healed. Three things must come
/// together on one store: an old binary that writes a row under the ID of a
/// row that left a loaded scope without the scope's tombstone, another
/// process of a current binary that heals that row, and this process holding
/// the scope loaded. The stamp is then equal and this process knows of no
/// heal. A search reuses the loaded index and nothing marks it, so the
/// scope's searches can return stale results, again and again, until the
/// scope is next built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScopeRowStamp {
    rows: i64,
    last_point_id: Option<i64>,
}

impl ScopeRowStamp {
    /// The stamp once `point_ids`, ascending and above every earlier ID of
    /// the scope, joined it.
    fn with_appended(self, point_ids: &[i64]) -> Self {
        Self {
            rows: self
                .rows
                .saturating_add(i64::try_from(point_ids.len()).unwrap_or(i64::MAX)),
            last_point_id: point_ids.last().copied().or(self.last_point_id),
        }
    }
}

/// Reads a scope's [`ScopeRowStamp`]. Both columns come from the scope's
/// entries in `idx_memory_metadata_session_id` (the point ID is the row ID),
/// so the table's rows are not visited.
const SCOPE_ROW_STAMP_SQL: &str =
    "SELECT COUNT(*), MAX(point_id) FROM memory_metadata WHERE session_id = ?1";

/// The stamp of `session_id`'s scope in the database.
fn read_scope_row_stamp(
    conn: &Connection,
    session_id: &SessionId,
) -> Result<ScopeRowStamp, MemoryStoreError> {
    conn.query_row(
        SCOPE_ROW_STAMP_SQL,
        params![session_id.to_string()],
        |row| {
            Ok(ScopeRowStamp {
                rows: row.get(0)?,
                last_point_id: row.get(1)?,
            })
        },
    )
    .map_err(|e| MemoryStoreError::Storage(e.to_string()))
}

/// Finds one row whose projection cell an old binary left NULL. A search of
/// `idx_memory_metadata_session_id` for NULL: it visits no row of any scope.
const LEGACY_ROW_PROBE_SQL: &str = "SELECT 1 FROM memory_metadata WHERE session_id IS NULL LIMIT 1";

/// Whether the store holds a row an old binary wrote that nothing has healed
/// yet (see [`backfill_null_session_ids`]), in any scope.
///
/// A publisher asks this inside its transaction, before it writes. With such
/// a row in the store it neither heals the row there nor judges its live
/// index by the [`ScopeRowStamp`], which does not count the row: it does what
/// it did before the stamp existed. A finalization then builds its scope
/// from the database after its commit, whatever the scope's state; that
/// build heals first and answers the heal's fault. A batch indexed directly
/// adds to the live index it finds.
fn store_holds_legacy_row(conn: &Connection) -> Result<bool, MemoryStoreError> {
    conn.query_row(LEGACY_ROW_PROBE_SQL, [], |_| Ok(()))
        .optional()
        .map(|row| row.is_some())
        .map_err(|e| MemoryStoreError::Storage(e.to_string()))
}

/// Whether an embedding has a direction cosine distance can compare.
///
/// A zero (or non-finite) vector has none: `DistCosine` scores it at distance
/// 0, a perfect match, against every vector. Such embeddings are never put in
/// the index and never used as a query, whatever produced them (empty text, or
/// an injected model that maps unknown text to zero).
fn embedding_can_match(embedding: &[f32]) -> bool {
    let norm_sq: f32 = embedding.iter().map(|x| x * x).sum();
    norm_sq.is_finite() && norm_sq > 0.0
}

fn bounded_index_elements_hint(entries: usize) -> usize {
    entries.max(MIN_INDEX_ELEMENTS_HINT)
}

fn new_hnsw_index(max_elements_hint: usize, params: HnswParams) -> MemoryHnswIndex {
    Hnsw::<'static, f32, DistCosine>::new(
        params.max_nb_connection,
        bounded_index_elements_hint(max_elements_hint),
        params.max_layer,
        params.ef_construction,
        DistCosine {},
    )
}

/// Build (or rebuild) a single scoped HNSW index from the rows that currently
/// survive in SQLite for `session_id`.
///
/// This is both the lazy per-scope loader (scope indexes are built on first
/// use, never on open) and the repair path after a partial in-memory insert
/// (where the DB rows were rolled back): the live index derives purely from
/// committed DB state, leaving no phantom neighbor slots that point at
/// DB-deleted records. NULL projection cells are healed first so rows written
/// by an old binary are never invisible to the indexed scoped SELECT.
///
/// The index records the stamp of the rows it was built from
/// ([`ScopeRowStamp`]). Stamp and rows are read in one snapshot: a row another
/// connection commits between two separate reads would be in one and not in
/// the other, and an index that claims a row it does not hold would never be
/// built again.
///
/// It also records the heals of this process that had passed before its rows
/// were read ([`HealGeneration`]): after this build's own heal, and before
/// the snapshot is opened. Taken any later (after the read, the embedding or
/// the publication of the index), the record would cover a heal that landed
/// after the rows were read, and an index built from the older rows would
/// pass for one that has seen it.
fn rebuild_scoped_index_from_db(
    conn: &Connection,
    session_id: &SessionId,
    embedding_model: &dyn EmbeddingModel,
    params: HnswParams,
    heal_generation: &HealGeneration,
) -> Result<ScopedHnswIndex, MemoryStoreError> {
    backfill_null_session_ids(conn, heal_generation)?;
    // Before the read below, not after it: see above.
    let heals_seen = heal_generation.current();
    // A caller already inside a transaction reads under its snapshot.
    let snapshot = if conn.is_autocommit() {
        Some(
            conn.unchecked_transaction()
                .map_err(|e| MemoryStoreError::Storage(e.to_string()))?,
        )
    } else {
        None
    };
    let stamp = read_scope_row_stamp(conn, session_id)?;
    let mut scoped: Vec<(i64, Vec<u8>)> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT t.point_id, t.content \
                 FROM memory_text t \
                 JOIN memory_metadata m ON m.point_id = t.point_id \
                 WHERE m.session_id = ?1 \
                 ORDER BY t.point_id ASC",
            )
            .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
        let mapped = stmt
            .query_map(params![session_id.to_string()], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
        for row in mapped {
            scoped.push(row.map_err(|e| MemoryStoreError::Storage(e.to_string()))?);
        }
    }
    if let Some(snapshot) = snapshot {
        // Nothing was written: this only ends the read.
        snapshot
            .commit()
            .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
    }

    let index = ScopedHnswIndex::new(scoped.len(), params, stamp, heals_seen);
    for (point_id, text) in scoped {
        let text = decode_memory_text(point_id, text)?;
        let point_id =
            usize::try_from(point_id).map_err(|_| MemoryStoreError::PointIdOutOfRange)?;
        let embedding = embedding_model.embed(&text);
        index.insert(&embedding, point_id);
    }
    Ok(index)
}

/// Decode durable memory text bytes, failing closed on corruption.
///
/// Corrupt durable bytes must surface as the typed
/// [`MemoryStoreError::TextCorruption`] fault — never lossy-decoded into
/// searchable/returned memory content.
fn decode_memory_text(point_id: i64, bytes: Vec<u8>) -> Result<String, MemoryStoreError> {
    String::from_utf8(bytes).map_err(|_| MemoryStoreError::TextCorruption { point_id })
}

/// Live state of one session-scoped HNSW index.
///
/// `Poisoned` is the fail-closed marker for a scope whose live index could not
/// be repaired from durable state after a partial batch failure: reads return
/// the typed [`MemoryStoreError::ScopePoisoned`] fault instead of serving a
/// candidate set known to diverge from the durable store. The next index
/// attempt (or a store reopen) rebuilds the scope from durable rows.
enum ScopedIndexState {
    Live(ScopedHnswIndex),
    Poisoned,
}

#[cfg(test)]
struct BlockingMutationPause {
    reached: std::sync::Barrier,
    release: std::sync::Barrier,
}

#[cfg(test)]
impl BlockingMutationPause {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            reached: std::sync::Barrier::new(2),
            release: std::sync::Barrier::new(2),
        })
    }
}

struct ScopedHnswIndex {
    index: MemoryHnswIndex,
    /// The scope's durable rows this index holds. A publisher that adds
    /// points to the index moves it with them.
    rows: ScopeRowStamp,
    /// The store's [`HealGeneration`] before this index's rows were read: a
    /// publisher takes the index as current only while it stands there.
    heals_seen: u64,
    #[cfg(test)]
    max_elements_hint: usize,
}

impl ScopedHnswIndex {
    fn new(
        max_elements_hint: usize,
        params: HnswParams,
        rows: ScopeRowStamp,
        heals_seen: u64,
    ) -> Self {
        let max_elements_hint = bounded_index_elements_hint(max_elements_hint);
        Self {
            index: new_hnsw_index(max_elements_hint, params),
            rows,
            heals_seen,
            #[cfg(test)]
            max_elements_hint,
        }
    }

    /// Insert a point; an embedding that cannot match (see
    /// [`embedding_can_match`]) is left out so it never occupies a
    /// nearest-neighbor slot.
    fn insert(&self, embedding: &[f32], point_id: usize) {
        if embedding_can_match(embedding) {
            self.index.insert((embedding, point_id));
        }
    }
}

/// HNSW-backed memory store with SQLite metadata persistence.
///
/// Manual `Debug`: the scoped HNSW indices are large native structures with
/// no useful (or derivable) `Debug` form, so the projection prints the
/// durable identity facts only.
pub struct HnswMemoryStore {
    // SAFETY NOTE: we use `'static` because `hnsw_rs` 0.3 copies inserted vectors
    // into owned internal storage. If a future `hnsw_rs` release changes this to
    // borrow caller memory, this type must be revisited before upgrading.
    indices: Arc<std::sync::RwLock<HashMap<SessionId, ScopedIndexState>>>,
    db_path: PathBuf,
    insert_lock: Arc<Mutex<()>>,
    /// The heals of this process in this store's database file, shared with
    /// every other store this process has open on it.
    heal_generation: HealGeneration,
    path: PathBuf,
    /// Injected typed ranking policy: the authority for embedding generation
    /// and HNSW index parameters (not store-local constants).
    policy: MemoryRankingPolicy,
    /// Test-only fault injector: when set, the in-memory HNSW insert loop fails
    /// after the configured number of successful inserts within a batch,
    /// simulating a partial mid-batch failure so the rollback/repair path can be
    /// exercised deterministically. Production builds never carry this field.
    #[cfg(test)]
    fail_hnsw_insert_after: Arc<std::sync::atomic::AtomicI64>,
    /// One-shot deterministic cancellation windows used by crash-safety
    /// tests. Production builds carry neither hook.
    #[cfg(test)]
    stage_commit_pause: std::sync::Mutex<Option<Arc<BlockingMutationPause>>>,
    #[cfg(test)]
    finalize_publish_pause: std::sync::Mutex<Option<Arc<BlockingMutationPause>>>,
}

impl std::fmt::Debug for HnswMemoryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HnswMemoryStore")
            .field("db_path", &self.db_path)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl HnswMemoryStore {
    /// Open or create a memory store at the given directory using the default
    /// ranking policy ([`default_ranking_policy`]).
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, MemoryStoreError> {
        Self::open_with_policy(dir, default_ranking_policy())
    }

    /// Open or create a memory store at the given directory with an injected
    /// typed ranking policy that owns embedding generation and HNSW parameters.
    ///
    /// Opening is cheap: it runs the idempotent durable-format migration and
    /// the NULL projection-cell heal only — no scope scans and no embedding
    /// work. Per-scope live indexes are built lazily on first use (search /
    /// index / enumerate / drop).
    pub fn open_with_policy(
        dir: impl AsRef<Path>,
        policy: MemoryRankingPolicy,
    ) -> Result<Self, MemoryStoreError> {
        let dir = dir.as_ref();
        std::fs::create_dir_all(dir).map_err(MemoryStoreError::Io)?;

        let db_path = dir.join("memory.sqlite3");
        // `open_connection` brings the schema domain up to date.
        let conn = open_connection(&db_path)?;
        let heal_generation = HealGeneration::of(&db_path);
        // Heal on every open: rows an old binary wrote since the last heal
        // must never stay invisible to scoped SQL.
        backfill_null_session_ids(&conn, &heal_generation)?;

        Ok(Self {
            indices: Arc::new(std::sync::RwLock::new(HashMap::new())),
            db_path,
            insert_lock: Arc::new(Mutex::new(())),
            heal_generation,
            path: dir.to_path_buf(),
            policy,
            #[cfg(test)]
            fail_hnsw_insert_after: Arc::new(std::sync::atomic::AtomicI64::new(-1)),
            #[cfg(test)]
            stage_commit_pause: std::sync::Mutex::new(None),
            #[cfg(test)]
            finalize_publish_pause: std::sync::Mutex::new(None),
        })
    }

    /// Get the storage directory path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    fn hnsw_index_count(&self) -> usize {
        self.indices.read().unwrap().len()
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    fn hnsw_point_count(&self) -> usize {
        self.indices
            .read()
            .unwrap()
            .values()
            .map(|state| match state {
                ScopedIndexState::Live(index) => index.index.get_nb_point(),
                ScopedIndexState::Poisoned => 0,
            })
            .sum()
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    fn hnsw_index_hints(&self) -> Vec<usize> {
        self.indices
            .read()
            .unwrap()
            .values()
            .filter_map(|state| match state {
                ScopedIndexState::Live(index) => Some(index.max_elements_hint),
                ScopedIndexState::Poisoned => None,
            })
            .collect()
    }

    /// Test-only: arm the in-memory HNSW insert loop to fail after `after`
    /// successful inserts within the next batch (`-1` disables injection).
    #[cfg(test)]
    fn arm_hnsw_insert_failure_after(&self, after: i64) {
        self.fail_hnsw_insert_after
            .store(after, std::sync::atomic::Ordering::Release);
    }

    #[cfg(test)]
    fn arm_stage_commit_pause(&self) -> Arc<BlockingMutationPause> {
        let pause = BlockingMutationPause::new();
        *self
            .stage_commit_pause
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&pause));
        pause
    }

    #[cfg(test)]
    fn arm_finalize_publish_pause(&self) -> Arc<BlockingMutationPause> {
        let pause = BlockingMutationPause::new();
        *self
            .finalize_publish_pause
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&pause));
        pause
    }
}

/// This store's live index of a scope, as a publisher finds it under the
/// publication lock.
enum LiveScope {
    /// No index: the scope's first use builds one from the database.
    Unloaded,
    /// An index that holds these rows of the scope, and that no heal of this
    /// process has passed.
    Loaded(ScopeRowStamp),
    /// An index whose rows were read before a heal of this process: it can
    /// hold a point for a row that left, under an ID an old binary issued
    /// again ([`HealGeneration`]). It is not judged by its stamp.
    PassedByAHeal,
    /// The fail-closed marker; see [`ScopedIndexState::Poisoned`].
    Poisoned,
}

impl LiveScope {
    /// The live index of `session_id`'s scope in `indices`, judged against
    /// `heals_now`: the store's [`HealGeneration`] as the publisher read it
    /// before it reads the scope's stamp. A publisher reads the index under
    /// the publication lock, so no other publisher and no lazy load changes
    /// it before the publisher does; only a search that meets the scope's
    /// tombstone can still remove it.
    fn of(
        indices: &std::sync::RwLock<HashMap<SessionId, ScopedIndexState>>,
        session_id: &SessionId,
        heals_now: u64,
    ) -> Result<Self, MemoryStoreError> {
        Ok(
            match indices
                .read()
                .map_err(|_| MemoryStoreError::LockPoisoned)?
                .get(session_id)
            {
                None => Self::Unloaded,
                Some(ScopedIndexState::Poisoned) => Self::Poisoned,
                Some(ScopedIndexState::Live(index)) if index.heals_seen == heals_now => {
                    Self::Loaded(index.rows)
                }
                Some(ScopedIndexState::Live(_)) => Self::PassedByAHeal,
            },
        )
    }

    /// The scope's rows in the database before the publisher's transaction
    /// `tx` writes any: what a loaded index that is current holds. Read in
    /// that transaction, and only for a loaded index a stamp can judge.
    fn rows_before_publication(
        &self,
        tx: &Transaction<'_>,
        session_id: &SessionId,
    ) -> Result<Option<ScopeRowStamp>, MemoryStoreError> {
        match self {
            Self::Loaded(_) => read_scope_row_stamp(tx, session_id).map(Some),
            Self::Unloaded | Self::PassedByAHeal | Self::Poisoned => Ok(None),
        }
    }
}

/// What a finalization does to its scope's live index once its rows are
/// committed.
enum LiveIndexUpdate {
    /// The scope is not loaded in this store: nothing. Its first use builds
    /// the index from the database, the finalization's rows included.
    None,
    /// The loaded index held exactly the scope's rows before the
    /// finalization (`held`): it gains the points of the rows the
    /// finalization moved, and holds `rows` afterwards.
    Extend {
        held: ScopeRowStamp,
        points: Vec<(usize, Vec<f32>)>,
        rows: ScopeRowStamp,
    },
    /// The loaded index did not hold the scope's rows, a heal of this process
    /// has passed it, the scope is poisoned, or the store holds an unhealed
    /// row of an old binary: this index, built from the database, replaces
    /// what was there.
    Rebuild(ScopedHnswIndex),
}

impl HnswMemoryStore {
    /// Publish one staged durable batch, idempotently: its entries move into
    /// the ordinary memory tables and the stage flips to finalized in one
    /// SQLite transaction, then the scope's live index follows the committed
    /// rows. The work follows the stage, not the scope:
    ///
    /// - a scope this store has not loaded gets no index work: its first use
    ///   builds the index from the database, these rows included;
    /// - a loaded index that held exactly the scope's rows before this call
    ///   (see [`ScopeRowStamp`]), and that no heal of this process has passed
    ///   (see [`HealGeneration`]), gains the stage's entries;
    /// - a loaded index that did not hold them (another store over the same
    ///   files wrote to the scope, or an earlier publication stopped between
    ///   its commit and its index update), or that a heal has passed, is
    ///   built from the database again, and so is a poisoned scope.
    ///
    /// None of this is judged while the store holds a row of an old binary
    /// that nothing has healed ([`store_holds_legacy_row`]): the scope's
    /// index is then built from the database after the commit, loaded or
    /// not, as it was before a finalization could extend one.
    ///
    /// A build that fails poisons the scope and its error is this call's
    /// answer, after the commit.
    ///
    /// Answers the batch's entry count and the records this call published:
    /// the stage's entries when it moved them, none when the stage was
    /// finalized already or the scope was dropped.
    async fn finalize_compaction_stage(
        &self,
        projection: &CompactionProjectionId,
    ) -> Result<(usize, Vec<MemoryRecord>), MemoryStoreError> {
        let db_path = self.db_path.clone();
        let indices = Arc::clone(&self.indices);
        let heal_generation = self.heal_generation.clone();
        let projection = projection.clone();
        let embedding_model = Arc::clone(self.policy.embedding_model());
        let hnsw_params = self.policy.hnsw_params();
        #[cfg(test)]
        let finalize_publish_pause = self
            .finalize_publish_pause
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let publication_guard = Arc::clone(&self.insert_lock).lock_owned().await;
        tokio::task::spawn_blocking(
            move || -> Result<(usize, Vec<MemoryRecord>), MemoryStoreError> {
                let _publication_guard = publication_guard;
                let mut conn = open_connection(&db_path)?;
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                if scope_is_tombstoned(&tx, projection.session_id())? {
                    // The RuntimeStore may still carry a pending outbox row
                    // when session deletion wins. Return a successful zero
                    // publication so that authority can acknowledge/clear the
                    // outbox, while defensively purging any stale rows left by
                    // an interleaving or older writer.
                    let healed = backfill_null_session_ids(&tx, &heal_generation)?;
                    let session_param = projection.session_id().to_string();
                    tx.execute(
                        "DELETE FROM memory_text WHERE point_id IN \
                         (SELECT point_id FROM memory_metadata WHERE session_id = ?1)",
                        params![session_param],
                    )
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    tx.execute(
                        "DELETE FROM memory_metadata WHERE session_id = ?1",
                        params![session_param],
                    )
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    tx.execute(
                        "DELETE FROM memory_compaction_stage WHERE session_id = ?1",
                        params![session_param],
                    )
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    tx.commit()
                        .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    if healed > 0 {
                        // The heal is visible to other connections from here.
                        heal_generation.advance();
                    }
                    indices
                        .write()
                        .map_err(|_| MemoryStoreError::LockPoisoned)?
                        .remove(projection.session_id());
                    return Ok((0, Vec::new()));
                }
                // A row of an old binary that nothing has healed yet, anywhere
                // in the store: this call then judges nothing and does what
                // a finalization did before it could extend a live index.
                let legacy_row = store_holds_legacy_row(&tx)?;
                // The heals of this process, read inside the transaction and
                // before the scope's stamp. The transaction's snapshot is
                // fixed, and a heal moves the generation before its first
                // write: a heal whose write this judgment can see has moved
                // it already.
                let heals_now = heal_generation.current();
                // What this store's live index of the scope holds, and the
                // scope's rows before this call moves any.
                let live_scope = LiveScope::of(&indices, projection.session_id(), heals_now)?;
                let rows_before = if legacy_row {
                    None
                } else {
                    live_scope.rows_before_publication(&tx, projection.session_id())?
                };
                let (entries_json, indexed_entries_i64, state) = tx
                    .query_row(
                        "SELECT entries_json, indexed_entries, state FROM memory_compaction_stage \
                         WHERE session_id = ?1 AND parent_revision = ?2 AND revision = ?3 \
                           AND commit_fingerprint = ?4",
                        params![
                            projection.session_id().to_string(),
                            projection.parent_revision(),
                            projection.revision(),
                            projection.commit_fingerprint(),
                        ],
                        |row| {
                            Ok((
                                row.get::<_, Vec<u8>>(0)?,
                                row.get::<_, i64>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?
                    .ok_or_else(|| {
                        MemoryStoreError::Storage(format!(
                            "missing durable compaction stage for committed rewrite {}",
                            projection.revision()
                        ))
                    })?;
                let indexed_entries = usize::try_from(indexed_entries_i64)
                    .map_err(|_| MemoryStoreError::PointIdOutOfRange)?;
                // What this call publishes, answered to a caller that reads
                // the batch (`finalize_compaction_batch_reporting`): the
                // stage's entries, moved out once their rows are written,
                // and the point IDs their rows took.
                let mut published = Vec::new();
                let mut moved_point_ids = Vec::new();
                if state == "staged" {
                    let entries: Vec<DurableCompactionStageEntry> =
                        serde_json::from_slice(&entries_json)
                            .map_err(|error| MemoryStoreError::Embedding(error.to_string()))?;
                    if entries.len() != indexed_entries {
                        return Err(MemoryStoreError::Storage(
                            "durable compaction stage entry count is corrupt".to_string(),
                        ));
                    }
                    let point_ids = allocate_point_ids(&tx, indexed_entries)?;
                    let session_param = projection.session_id().to_string();
                    for (point_id, entry) in point_ids.iter().zip(&entries) {
                        let metadata_json = serde_json::to_vec(&entry.metadata)
                            .map_err(|error| MemoryStoreError::Embedding(error.to_string()))?;
                        tx.execute(
                            "INSERT INTO memory_metadata (point_id, metadata_json, session_id) \
                             VALUES (?1, ?2, ?3)",
                            params![point_id, metadata_json, session_param],
                        )
                        .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                        tx.execute(
                            "INSERT INTO memory_text (point_id, content) VALUES (?1, ?2)",
                            params![point_id, entry.content.as_bytes()],
                        )
                        .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    }
                    tx.execute(
                        "UPDATE memory_compaction_stage \
                         SET state = 'finalized', entries_json = ?5 \
                         WHERE session_id = ?1 AND parent_revision = ?2 AND revision = ?3 \
                           AND commit_fingerprint = ?4",
                        params![
                            projection.session_id().to_string(),
                            projection.parent_revision(),
                            projection.revision(),
                            projection.commit_fingerprint(),
                            b"[]".as_slice(),
                        ],
                    )
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    published = entries
                        .into_iter()
                        .map(|entry| MemoryRecord {
                            content: entry.content,
                            metadata: entry.metadata,
                        })
                        .collect();
                    moved_point_ids = point_ids;
                } else if state != "finalized" {
                    return Err(MemoryStoreError::Storage(format!(
                        "unknown durable compaction stage state '{state}'"
                    )));
                }
                tx.commit()
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;

                // Cancellation-safe publication: this blocking owner continues
                // after an awaiting future is dropped, and brings the live
                // index up to the just-committed durable rows before
                // returning. The moved entries are embedded here, after the
                // transaction and before the index lock is taken.
                let build = || {
                    rebuild_scoped_index_from_db(
                        &conn,
                        projection.session_id(),
                        embedding_model.as_ref(),
                        hnsw_params,
                        &heal_generation,
                    )
                    .map(LiveIndexUpdate::Rebuild)
                };
                let update = if legacy_row {
                    // The path of every finalization before one could extend
                    // an index, whole and whatever the scope's state: the
                    // build heals the old binary's row first, and its fault
                    // is this call's answer.
                    build()
                } else {
                    match (live_scope, rows_before) {
                        (LiveScope::Unloaded, _) => Ok(LiveIndexUpdate::None),
                        (LiveScope::Loaded(held), Some(rows_before)) if held == rows_before => {
                            moved_point_ids
                                .iter()
                                .zip(&published)
                                .map(|(point_id, record)| {
                                    usize::try_from(*point_id)
                                        .map(|point_id| {
                                            (point_id, embedding_model.embed(&record.content))
                                        })
                                        .map_err(|_| MemoryStoreError::PointIdOutOfRange)
                                })
                                .collect::<Result<Vec<_>, _>>()
                                .map(|points| LiveIndexUpdate::Extend {
                                    held,
                                    points,
                                    rows: held.with_appended(&moved_point_ids),
                                })
                        }
                        (
                            LiveScope::Loaded(_) | LiveScope::PassedByAHeal | LiveScope::Poisoned,
                            _,
                        ) => build(),
                    }
                };
                #[cfg(test)]
                if let Some(pause) = finalize_publish_pause {
                    pause.reached.wait();
                    pause.release.wait();
                }
                let mut live = indices
                    .write()
                    .map_err(|_| MemoryStoreError::LockPoisoned)?;
                match update {
                    Ok(LiveIndexUpdate::None) => {}
                    Ok(LiveIndexUpdate::Extend { held, points, rows }) => {
                        let extended = match live.get_mut(projection.session_id()) {
                            Some(ScopedIndexState::Live(index)) if index.rows == held => {
                                for (point_id, embedding) in &points {
                                    index.insert(embedding, *point_id);
                                }
                                index.rows = rows;
                                true
                            }
                            // The scope was unloaded meanwhile (a search that
                            // met its tombstone does that): nothing to extend.
                            None => true,
                            Some(_) => false,
                        };
                        if !extended {
                            // Not the index this update was prepared for.
                            // Unload it: the next use builds the scope from
                            // the database.
                            live.remove(projection.session_id());
                        }
                    }
                    Ok(LiveIndexUpdate::Rebuild(rebuilt)) => {
                        live.insert(
                            projection.session_id().clone(),
                            ScopedIndexState::Live(rebuilt),
                        );
                    }
                    Err(error) => {
                        live.insert(projection.session_id().clone(), ScopedIndexState::Poisoned);
                        return Err(error);
                    }
                }
                Ok((indexed_entries, published))
            },
        )
        .await
        .map_err(|error| {
            MemoryStoreError::TaskJoin(format!("finalize task join failed: {error}"))
        })?
    }
}

#[async_trait]
impl MemoryStore for HnswMemoryStore {
    fn compaction_projection_persistence(&self) -> CompactionProjectionPersistence {
        CompactionProjectionPersistence::DurableStaged
    }

    async fn stage_compaction_batch(
        &self,
        projection: CompactionProjectionId,
        batch: MemoryIndexBatch,
    ) -> Result<CompactionStageReceipt, MemoryStoreError> {
        let (scope, requests) = batch.into_parts();
        if scope.session_id() != projection.session_id() {
            return Err(MemoryStoreError::Scope(format!(
                "compaction projection session {} is outside batch scope {}",
                projection.session_id(),
                scope.session_id()
            )));
        }
        let mut entries = Vec::new();
        for request in requests {
            let (_scope, content, metadata) = request.into_parts();
            // `normalized` turns empty or whitespace-only text into
            // `Excluded(EmptyText)`, so it is skipped like any exclusion.
            if let MemoryIndexableContent::Indexable(content) = content.normalized() {
                entries.push(DurableCompactionStageEntry { content, metadata });
            }
        }
        let staged_entries = entries.len();
        let entries_json = serde_json::to_vec(&entries)
            .map_err(|error| MemoryStoreError::Embedding(error.to_string()))?;
        let payload_digest = compaction_stage_payload_digest(&entries)?;
        let indexed_entries =
            i64::try_from(staged_entries).map_err(|_| MemoryStoreError::PointIdOutOfRange)?;
        let db_path = self.db_path.clone();
        let projection_for_write = projection.clone();
        #[cfg(test)]
        let stage_commit_pause = self
            .stage_commit_pause
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let publication_guard = Arc::clone(&self.insert_lock).lock_owned().await;
        let tombstoned = tokio::task::spawn_blocking(move || -> Result<bool, MemoryStoreError> {
            let _publication_guard = publication_guard;
            let mut conn = open_connection(&db_path)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
            if scope_is_tombstoned(&tx, projection_for_write.session_id())? {
                // A stale agent may retry its pre-delete stage after the
                // canonical session owner is gone. Acknowledge the exact
                // request as a zero stage so the caller can unwind normally,
                // but never recreate durable or live projection state.
                tx.execute(
                    "DELETE FROM memory_compaction_stage WHERE session_id = ?1",
                    params![projection_for_write.session_id().to_string()],
                )
                .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                tx.commit()
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                return Ok(true);
            }
            let existing = tx
                .query_row(
                    "SELECT payload_digest, indexed_entries, state FROM memory_compaction_stage \
                     WHERE session_id = ?1 AND parent_revision = ?2 AND revision = ?3 \
                       AND commit_fingerprint = ?4",
                    params![
                        projection_for_write.session_id().to_string(),
                        projection_for_write.parent_revision(),
                        projection_for_write.revision(),
                        projection_for_write.commit_fingerprint(),
                    ],
                    |row| {
                        Ok((
                            row.get::<_, Vec<u8>>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
            if let Some((existing_digest, existing_count, state)) = existing {
                let compatible = existing_count == indexed_entries
                    && existing_digest == payload_digest
                    && matches!(state.as_str(), "staged" | "finalized");
                if !compatible {
                    return Err(MemoryStoreError::Storage(
                        "conflicting durable compaction stage for the same transcript rewrite"
                            .to_string(),
                    ));
                }
                tx.commit()
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO memory_compaction_stage \
                 (session_id, parent_revision, revision, commit_fingerprint, entries_json, payload_digest, indexed_entries, state) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'staged')",
                params![
                    projection_for_write.session_id().to_string(),
                    projection_for_write.parent_revision(),
                    projection_for_write.revision(),
                    projection_for_write.commit_fingerprint(),
                    entries_json,
                    payload_digest,
                    indexed_entries,
                ],
            )
            .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
            tx.commit()
                .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
            #[cfg(test)]
            if let Some(pause) = stage_commit_pause {
                pause.reached.wait();
                pause.release.wait();
            }
            Ok(false)
        })
        .await
        .map_err(|error| MemoryStoreError::TaskJoin(format!("stage task join failed: {error}")))??;

        Ok(CompactionStageReceipt {
            projection,
            staged_entries: if tombstoned { 0 } else { staged_entries },
        })
    }

    async fn finalize_compaction_batch(
        &self,
        projection: &CompactionProjectionId,
    ) -> Result<MemoryIndexReceipt, MemoryStoreError> {
        let (indexed_entries, _published) = self.finalize_compaction_stage(projection).await?;
        Ok(MemoryIndexReceipt {
            scope: meerkat_core::memory::MemoryIndexScope::for_session(
                projection.session_id().clone(),
            ),
            indexed_entries,
        })
    }

    async fn finalize_compaction_batch_reporting(
        &self,
        projection: &CompactionProjectionId,
    ) -> Result<Vec<MemoryRecord>, MemoryStoreError> {
        self.finalize_compaction_stage(projection)
            .await
            .map(|(_indexed_entries, published)| published)
    }

    async fn abort_compaction_batch(
        &self,
        projection: &CompactionProjectionId,
    ) -> Result<(), MemoryStoreError> {
        let db_path = self.db_path.clone();
        let projection = projection.clone();
        let publication_guard = Arc::clone(&self.insert_lock).lock_owned().await;
        tokio::task::spawn_blocking(move || -> Result<(), MemoryStoreError> {
            let _publication_guard = publication_guard;
            let conn = open_connection(&db_path)?;
            conn.execute(
                "DELETE FROM memory_compaction_stage \
                 WHERE session_id = ?1 AND parent_revision = ?2 AND revision = ?3 \
                   AND commit_fingerprint = ?4 \
                   AND state = 'staged'",
                params![
                    projection.session_id().to_string(),
                    projection.parent_revision(),
                    projection.revision(),
                    projection.commit_fingerprint(),
                ],
            )
            .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
            Ok(())
        })
        .await
        .map_err(|error| {
            MemoryStoreError::TaskJoin(format!("abort task join failed: {error}"))
        })??;
        Ok(())
    }

    async fn reconcile_compaction_stages(
        &self,
        owner: &MemoryOwner,
        committed: &[CompactionProjectionId],
    ) -> Result<CompactionStageReconcileReceipt, MemoryStoreError> {
        let committed = committed
            .iter()
            .filter(|projection| projection.session_id() == owner.session_id())
            .map(|projection| {
                (
                    projection.parent_revision().to_string(),
                    projection.revision().to_string(),
                    projection.commit_fingerprint().to_string(),
                )
            })
            .collect::<std::collections::HashSet<_>>();
        let db_path = self.db_path.clone();
        let heal_generation = self.heal_generation.clone();
        let session_id = owner.session_id().clone();
        let publication_guard = Arc::clone(&self.insert_lock).lock_owned().await;
        tokio::task::spawn_blocking(
            move || -> Result<CompactionStageReconcileReceipt, MemoryStoreError> {
                let _publication_guard = publication_guard;
                let mut conn = open_connection(&db_path)?;
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                if scope_is_tombstoned(&tx, &session_id)? {
                    // Empty and non-empty RuntimeStore outbox authority both
                    // reconcile successfully after canonical scope deletion.
                    // Finalize will likewise acknowledge each exact pending
                    // projection with a zero publication, allowing the outbox
                    // owner to clear it without resurrecting memory.
                    let healed = backfill_null_session_ids(&tx, &heal_generation)?;
                    let session_param = session_id.to_string();
                    tx.execute(
                        "DELETE FROM memory_text WHERE point_id IN \
                         (SELECT point_id FROM memory_metadata WHERE session_id = ?1)",
                        params![session_param],
                    )
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    tx.execute(
                        "DELETE FROM memory_metadata WHERE session_id = ?1",
                        params![session_param],
                    )
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    tx.execute(
                        "DELETE FROM memory_compaction_stage WHERE session_id = ?1",
                        params![session_param],
                    )
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    tx.commit()
                        .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    if healed > 0 {
                        // The heal is visible to other connections from here.
                        heal_generation.advance();
                    }
                    return Ok(CompactionStageReconcileReceipt::default());
                }
                let mut staged = Vec::new();
                {
                    let mut statement = tx
                        .prepare(
                            "SELECT parent_revision, revision, commit_fingerprint FROM memory_compaction_stage \
                             WHERE session_id = ?1 AND state = 'staged'",
                        )
                        .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    let rows = statement
                        .query_map(params![session_id.to_string()], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        })
                        .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                    for row in rows {
                        staged.push(
                            row.map_err(|error| MemoryStoreError::Storage(error.to_string()))?,
                        );
                    }
                }
                let mut receipt = CompactionStageReconcileReceipt::default();
                for (parent_revision, revision, commit_fingerprint) in staged {
                    if committed.contains(&(
                        parent_revision.clone(),
                        revision.clone(),
                        commit_fingerprint.clone(),
                    )) {
                        receipt.retained_committed += 1;
                    } else {
                        tx.execute(
                            "DELETE FROM memory_compaction_stage \
                             WHERE session_id = ?1 AND parent_revision = ?2 AND revision = ?3 \
                               AND commit_fingerprint = ?4 \
                               AND state = 'staged'",
                            params![
                                session_id.to_string(),
                                parent_revision,
                                revision,
                                commit_fingerprint,
                            ],
                        )
                        .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                        receipt.aborted_orphans += 1;
                    }
                }
                tx.commit()
                    .map_err(|error| MemoryStoreError::Storage(error.to_string()))?;
                Ok(receipt)
            },
        )
        .await
        .map_err(|error| {
            MemoryStoreError::TaskJoin(format!("reconcile task join failed: {error}"))
        })?
    }

    async fn index_scoped_batch(
        &self,
        batch: MemoryIndexBatch,
    ) -> Result<MemoryIndexReceipt, MemoryStoreError> {
        let (receipt_scope, requests) = batch.into_parts();
        let mut entries = Vec::with_capacity(requests.len());
        for request in requests {
            let (_scope, content, metadata) = request.into_parts();
            // Store-side include/exclude gate (#319): the producer marks each
            // message Indexable(text) or Excluded(reason) via the typed
            // MemoryIndexableContent. The store indexes the former and skips
            // the latter, rather than the producer pre-flattening to a String
            // and dropping empties blindly. `normalized` makes empty or
            // whitespace-only text `Excluded(EmptyText)` whoever built it.
            let MemoryIndexableContent::Indexable(text) = content.normalized() else {
                continue;
            };
            let meta_json = serde_json::to_vec(&metadata)
                .map_err(|e| MemoryStoreError::Embedding(e.to_string()))?;
            let embedding = self.policy.embed(&text);
            entries.push((text, meta_json, embedding));
        }
        let indexed_entries = entries.len();
        if indexed_entries == 0 {
            return Ok(MemoryIndexReceipt {
                scope: receipt_scope,
                indexed_entries: 0,
            });
        }

        let db_path = self.db_path.clone();
        let indices = Arc::clone(&self.indices);
        let heal_generation = self.heal_generation.clone();
        let session_id = receipt_scope.session_id().clone();
        let hnsw_params = self.policy.hnsw_params();
        let embedding_model = Arc::clone(self.policy.embedding_model());
        #[cfg(test)]
        let fail_hnsw_insert_after = Arc::clone(&self.fail_hnsw_insert_after);

        // Serialize in-process inserts so live index updates apply in commit
        // order.
        let publication_guard = Arc::clone(&self.insert_lock).lock_owned().await;

        let insert_result = tokio::task::spawn_blocking(move || {
            let _publication_guard = publication_guard;
            let mut conn = open_connection(&db_path)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
            if scope_is_tombstoned(&tx, &session_id)? {
                tx.commit()
                    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                indices
                    .write()
                    .map_err(|_| MemoryStoreError::LockPoisoned)?
                    .remove(&session_id);
                return Ok::<usize, MemoryStoreError>(0);
            }
            // A row of an old binary that nothing has healed yet, anywhere in
            // the store: this batch then judges nothing and adds to the live
            // index it finds, as a batch did before an index was judged.
            let legacy_row = store_holds_legacy_row(&tx)?;
            // The heals of this process, read inside the transaction and
            // before the scope's stamp, as a finalization reads them.
            let heals_now = heal_generation.current();
            // Otherwise: the scope's rows before this batch writes any, when
            // this store holds a live index of the scope that no heal has
            // passed. The index is extended below only if these are the rows
            // it holds.
            let rows_before = if legacy_row {
                None
            } else {
                LiveScope::of(&indices, &session_id, heals_now)?
                    .rows_before_publication(&tx, &session_id)?
            };
            // Transactional point-ID allocation: IDs come from the durable
            // allocator inside the same transaction as the row writes, so
            // concurrent instances over the same file can never allocate
            // colliding IDs and dropped scopes never recycle theirs. A batch
            // that fails after commit burns its IDs (the rollback below never
            // rewinds the high-water mark).
            let point_ids = allocate_point_ids(&tx, indexed_entries)?;
            let session_param = session_id.to_string();
            for (point_id_i64, (content, meta_json, _embedding)) in point_ids.iter().zip(&entries) {
                tx.execute(
                    "INSERT INTO memory_metadata (point_id, metadata_json, session_id) \
                     VALUES (?1, ?2, ?3)",
                    params![point_id_i64, meta_json, session_param],
                )
                .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                tx.execute(
                    "INSERT INTO memory_text (point_id, content) VALUES (?1, ?2)",
                    params![point_id_i64, content.as_bytes()],
                )
                .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
            }
            tx.commit()
                .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;

            let index_result = (|| {
                let mut indices = indices
                    .write()
                    .map_err(|_| MemoryStoreError::LockPoisoned)?;
                // Self-heal: a previously poisoned scope is rebuilt wholesale
                // from the committed durable rows (which now include this
                // batch), restoring the durable-derived live index instead of
                // failing the scope forever.
                if matches!(indices.get(&session_id), Some(ScopedIndexState::Poisoned)) {
                    let rebuilt = rebuild_scoped_index_from_db(
                        &conn,
                        &session_id,
                        embedding_model.as_ref(),
                        hnsw_params,
                        &heal_generation,
                    )?;
                    indices.insert(session_id.clone(), ScopedIndexState::Live(rebuilt));
                    return Ok(());
                }
                let state = match indices.entry(session_id.clone()) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        // Lazy loading: an existing-but-unloaded scope must be
                        // built from the committed durable rows (which now
                        // include this batch) — starting from an empty live
                        // index here would silently hide the scope's prior
                        // entries from search.
                        let rebuilt = rebuild_scoped_index_from_db(
                            &conn,
                            &session_id,
                            embedding_model.as_ref(),
                            hnsw_params,
                            &heal_generation,
                        )?;
                        entry.insert(ScopedIndexState::Live(rebuilt));
                        return Ok(());
                    }
                };
                let ScopedIndexState::Live(index) = state else {
                    // Unreachable: the poisoned case returned above.
                    return Err(MemoryStoreError::ScopePoisoned);
                };
                // A live index that does not hold the scope's rows as they
                // stood before this batch (another store over the same files
                // wrote to the scope), or that a heal of this process has
                // passed, is not extended: it is built again from the
                // committed rows, which now include this batch.
                if !legacy_row && rows_before != Some(index.rows) {
                    *index = rebuild_scoped_index_from_db(
                        &conn,
                        &session_id,
                        embedding_model.as_ref(),
                        hnsw_params,
                        &heal_generation,
                    )?;
                    return Ok(());
                }
                // The enumerate index is consumed only by the `cfg(test)`
                // fault-injection seam below; in non-test builds it is unused.
                #[allow(clippy::unused_enumerate_index)]
                for (_ordinal, (point_id, (_content, _meta_json, embedding))) in
                    point_ids.iter().zip(&entries).enumerate()
                {
                    // Test-only fault injection: simulate a partial mid-batch
                    // HNSW failure after `fail_hnsw_insert_after` successful
                    // inserts so the rollback/repair path can be exercised.
                    #[cfg(test)]
                    {
                        let fail_after =
                            fail_hnsw_insert_after.load(std::sync::atomic::Ordering::Acquire);
                        if fail_after >= 0 && _ordinal as i64 >= fail_after {
                            return Err(MemoryStoreError::LockPoisoned);
                        }
                    }
                    let point_id = usize::try_from(*point_id)
                        .map_err(|_| MemoryStoreError::PointIdOutOfRange)?;
                    index.insert(embedding, point_id);
                }
                if !legacy_row {
                    // The index holds this batch's rows too.
                    index.rows = index.rows.with_appended(&point_ids);
                }
                // An index that was not judged keeps the stamp it had. The
                // scope's highest ID is now above that stamp, so no later
                // judgment takes this index as current: the next publication
                // that judges builds the scope.
                Ok::<(), MemoryStoreError>(())
            })();

            if let Err(error) = index_result {
                // Roll back this batch's committed rows, then repair the live
                // scoped index purely from the surviving durable rows.
                // `hnsw_rs` cannot remove already-inserted points, so a partial
                // insert above may have left live neighbor slots for point_ids
                // the rollback deletes; the rebuild mirrors the full re-index
                // crash recovery performs on `open`.
                let repair_result = (|| -> Result<ScopedHnswIndex, MemoryStoreError> {
                    let mut cleanup = open_connection(&db_path)?;
                    let tx = cleanup
                        .transaction()
                        .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                    for point_id_i64 in &point_ids {
                        tx.execute(
                            "DELETE FROM memory_metadata WHERE point_id = ?1",
                            params![point_id_i64],
                        )
                        .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                        tx.execute(
                            "DELETE FROM memory_text WHERE point_id = ?1",
                            params![point_id_i64],
                        )
                        .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                    }
                    tx.commit()
                        .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                    rebuild_scoped_index_from_db(
                        &cleanup,
                        &session_id,
                        embedding_model.as_ref(),
                        hnsw_params,
                        &heal_generation,
                    )
                })();

                // Fail closed in BOTH repair outcomes: a repaired scope serves
                // the durable-derived index; an unrepairable scope is poisoned
                // so reads surface the typed fault instead of phantom
                // (rolled-back) neighbor slots — the stale live index is never
                // left serving.
                let mut indices = indices
                    .write()
                    .map_err(|_| MemoryStoreError::LockPoisoned)?;
                match repair_result {
                    Ok(repaired) => {
                        indices.insert(session_id, ScopedIndexState::Live(repaired));
                        return Err(error);
                    }
                    Err(repair) => {
                        indices.insert(session_id, ScopedIndexState::Poisoned);
                        return Err(MemoryStoreError::ScopeRepairFailed {
                            original: Box::new(error),
                            repair: Box::new(repair),
                        });
                    }
                }
            }

            Ok::<usize, MemoryStoreError>(indexed_entries)
        })
        .await
        .map_err(|e| MemoryStoreError::TaskJoin(format!("index task join failed: {e}")))?;
        let published_entries = insert_result?;

        Ok(MemoryIndexReceipt {
            scope: receipt_scope,
            indexed_entries: published_entries,
        })
    }

    async fn search(
        &self,
        scope: &MemorySearchScope,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MemoryResult>, MemoryStoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        // First pass serves an already-loaded scope without touching the
        // insert lock. An unloaded scope reports back instead of loading
        // inline: the lazy rebuild-and-publish must be serialized with the
        // index/drop publishers (below), or a rebuild snapshot taken while a
        // batch commit is in flight would publish a stale live index.
        match self.search_pass(scope, query, limit, None).await? {
            Some(results) => Ok(results),
            None => {
                let publication_guard = Arc::clone(&self.insert_lock).lock_owned().await;
                match self
                    .search_pass(scope, query, limit, Some(publication_guard))
                    .await?
                {
                    Some(results) => Ok(results),
                    // Structurally unreachable: the load pass always loads.
                    // Fail closed rather than serve an empty result for a
                    // scope whose durable rows were never consulted.
                    None => Err(MemoryStoreError::Storage(
                        "scope load pass did not publish a live index".to_string(),
                    )),
                }
            }
        }
    }

    async fn enumerate_scoped(
        &self,
        scope: &MemorySearchScope,
        request: MemoryEnumerationRequest,
    ) -> Result<MemoryEnumerationPage, MemoryStoreError> {
        self.enumerate_scoped_impl(scope, request).await
    }

    async fn drop_scope(
        &self,
        owner: &MemoryOwner,
    ) -> Result<MemoryScopeDropReceipt, MemoryStoreError> {
        self.drop_scope_impl(owner).await
    }
}

impl HnswMemoryStore {
    /// One search attempt over the scope's live index.
    ///
    /// Returns `Ok(None)` when the scope has no live index and
    /// `load_if_missing` is false — the caller then retries under the insert
    /// lock so the lazy rebuild is serialized with the index/drop publishers.
    async fn search_pass(
        &self,
        scope: &MemorySearchScope,
        query: &str,
        limit: usize,
        publication_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<Option<Vec<MemoryResult>>, MemoryStoreError> {
        let load_if_missing = publication_guard.is_some();
        let query = query.to_owned();
        let scope = scope.clone();
        let db_path = self.db_path.clone();
        let indices = Arc::clone(&self.indices);
        let heal_generation = self.heal_generation.clone();
        let embedding_model = Arc::clone(self.policy.embedding_model());
        let hnsw_params = self.policy.hnsw_params();
        let ef_search = hnsw_params.ef_search;

        tokio::task::spawn_blocking(move || {
            // When this is the lazy publication pass, ownership of the guard
            // lives in the blocking owner. Dropping the caller's await cannot
            // let a newer writer publish and then be overwritten by this
            // older rebuild snapshot.
            let _publication_guard = publication_guard;
            let embedding = embedding_model.embed(&query);
            // A query with no direction (empty or whitespace-only text)
            // matches nothing; with cosine distance it would score every
            // point as a perfect match.
            if !embedding_can_match(&embedding) {
                return Ok(Some(Vec::new()));
            }
            let conn = open_connection(&db_path)?;
            if scope_is_tombstoned(&conn, scope.session_id())? {
                // Cross-instance finalization can publish a stale local index
                // after another instance commits the deletion tombstone. The
                // durable tombstone is checked before every cached-index read,
                // so that stale projection is discarded rather than served.
                indices
                    .write()
                    .map_err(|_| MemoryStoreError::LockPoisoned)?
                    .remove(scope.session_id());
                return Ok(Some(Vec::new()));
            }
            // Fast path: an already-loaded scope serves under the shared read
            // lock. An unloaded scope falls through to the lazy load below —
            // it must never early-return empty, which would silently hide the
            // scope's durable entries.
            let loaded_neighbors = {
                let indices = indices.read().map_err(|_| MemoryStoreError::LockPoisoned)?;
                match indices.get(scope.session_id()) {
                    None => None,
                    // Fail closed: a poisoned scope's candidate set is known to
                    // diverge from durable truth; surface the typed fault
                    // rather than serving phantom or partial results.
                    Some(ScopedIndexState::Poisoned) => {
                        return Err(MemoryStoreError::ScopePoisoned);
                    }
                    Some(ScopedIndexState::Live(index)) => {
                        Some(index.index.search(&embedding, limit, limit.max(ef_search)))
                    }
                }
            };
            let neighbors = match loaded_neighbors {
                Some(neighbors) => neighbors,
                None if !load_if_missing => return Ok(None),
                None => {
                    // Lazy per-scope load: build the live index from durable
                    // rows, publish it, and search it. The caller holds the
                    // insert lock, so no index/drop publisher can interleave
                    // between the rebuild snapshot and the publish. A scope
                    // published while we waited for the lock wins the map
                    // entry; this rebuild is then dropped. The
                    // poison/self-heal lifecycle applies to the published
                    // entry exactly as it does to eagerly-loaded scopes.
                    let rebuilt = rebuild_scoped_index_from_db(
                        &conn,
                        scope.session_id(),
                        embedding_model.as_ref(),
                        hnsw_params,
                        &heal_generation,
                    )?;
                    let mut indices = indices
                        .write()
                        .map_err(|_| MemoryStoreError::LockPoisoned)?;
                    match indices
                        .entry(scope.session_id().clone())
                        .or_insert(ScopedIndexState::Live(rebuilt))
                    {
                        ScopedIndexState::Poisoned => {
                            return Err(MemoryStoreError::ScopePoisoned);
                        }
                        ScopedIndexState::Live(index) => {
                            index.index.search(&embedding, limit, limit.max(ef_search))
                        }
                    }
                }
            };
            let mut results = Vec::with_capacity(neighbors.len());
            for neighbor in &neighbors {
                let point_id = i64::try_from(neighbor.d_id)
                    .map_err(|_| MemoryStoreError::PointIdOutOfRange)?;

                // A live neighbor slot without a durable row is index/store
                // divergence: fail closed with the typed fault instead of
                // silently skipping a candidate that consumed a
                // nearest-neighbor slot.
                let content = match conn
                    .query_row(
                        "SELECT content FROM memory_text WHERE point_id = ?1",
                        params![point_id],
                        |row| row.get::<_, Vec<u8>>(0),
                    )
                    .optional()
                    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?
                {
                    Some(bytes) => decode_memory_text(point_id, bytes)?,
                    None => return Err(MemoryStoreError::IndexDivergence { point_id }),
                };

                let metadata = match conn
                    .query_row(
                        "SELECT metadata_json FROM memory_metadata WHERE point_id = ?1",
                        params![point_id],
                        |row| row.get::<_, Vec<u8>>(0),
                    )
                    .optional()
                    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?
                {
                    Some(bytes) => serde_json::from_slice(&bytes)
                        .map_err(|e| MemoryStoreError::Embedding(e.to_string()))?,
                    None => return Err(MemoryStoreError::IndexDivergence { point_id }),
                };
                if !scope.includes(&metadata) {
                    continue;
                }

                // HNSW distance is cosine distance (0 = identical, 2 = opposite).
                // Convert to a 0..1 similarity score.
                let score = 1.0 - (neighbor.distance / 2.0);

                results.push(MemoryResult {
                    content,
                    metadata,
                    score,
                });
            }

            Ok::<Option<Vec<MemoryResult>>, MemoryStoreError>(Some(results))
        })
        .await
        .map_err(|e| MemoryStoreError::TaskJoin(format!("search task join failed: {e}")))?
    }

    async fn drop_scope_impl(
        &self,
        owner: &MemoryOwner,
    ) -> Result<MemoryScopeDropReceipt, MemoryStoreError> {
        let owner = owner.clone();
        let db_path = self.db_path.clone();
        let indices = Arc::clone(&self.indices);
        let heal_generation = self.heal_generation.clone();

        // Serialize with in-process inserts so a concurrent batch cannot
        // publish live points for rows this drop is deleting.
        let publication_guard = Arc::clone(&self.insert_lock).lock_owned().await;

        tokio::task::spawn_blocking(
            move || -> Result<MemoryScopeDropReceipt, MemoryStoreError> {
                let _publication_guard = publication_guard;
                let mut conn = open_connection(&db_path)?;
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                // Heal INSIDE the delete transaction: a mixed-version writer
                // inserting NULL-projection rows between an outside heal and
                // the scoped DELETE would leave its rows invisible to (and
                // surviving) the drop. The backfill is statement-at-a-time by
                // design so it composes with this caller transaction.
                let healed = backfill_null_session_ids(&tx, &heal_generation)?;
                let session_param = owner.session_id().to_string();
                tx.execute(
                    "INSERT INTO memory_scope_tombstone (session_id, drop_generation) \
                     VALUES (?1, 1) \
                     ON CONFLICT(session_id) DO UPDATE \
                     SET drop_generation = memory_scope_tombstone.drop_generation + 1",
                    params![session_param],
                )
                .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                // One transaction over both tables makes the drop all-or-nothing:
                // text rows go first (they are reachable only through the metadata
                // rows' point_ids), then the indexed metadata rows, whose count is
                // the receipt.
                tx.execute(
                    "DELETE FROM memory_text WHERE point_id IN \
                 (SELECT point_id FROM memory_metadata WHERE session_id = ?1)",
                    params![session_param],
                )
                .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                let dropped_entries = tx
                    .execute(
                        "DELETE FROM memory_metadata WHERE session_id = ?1",
                        params![session_param],
                    )
                    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                // Scope deletion also removes every invisible/finalized stage.
                // The separate scope tombstone is deliberately retained: a
                // pending runtime outbox or stale process can then receive a
                // successful zero-finalize acknowledgement without recreating
                // the stage or its visible rows.
                tx.execute(
                    "DELETE FROM memory_compaction_stage WHERE session_id = ?1",
                    params![session_param],
                )
                .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                tx.commit()
                    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                if healed > 0 {
                    // The heal is visible to other connections from here.
                    heal_generation.advance();
                }

                // Drop the in-memory scope entry (loaded, poisoned, or absent);
                // the next use lazily rebuilds from the now-empty durable rows.
                // `hnsw_rs` cannot remove points from a live index, so removing
                // the whole scope entry is the only shape that leaves no phantom
                // neighbors. The allocator's high-water mark is untouched: the
                // dropped IDs are never reused.
                let mut indices = indices
                    .write()
                    .map_err(|_| MemoryStoreError::LockPoisoned)?;
                indices.remove(owner.session_id());

                Ok(MemoryScopeDropReceipt {
                    owner,
                    dropped_entries,
                })
            },
        )
        .await
        .map_err(|e| MemoryStoreError::TaskJoin(format!("drop task join failed: {e}")))?
    }

    async fn enumerate_scoped_impl(
        &self,
        scope: &MemorySearchScope,
        request: MemoryEnumerationRequest,
    ) -> Result<MemoryEnumerationPage, MemoryStoreError> {
        if request.limit == 0 {
            return Err(MemoryStoreError::EnumerationLimitZero);
        }
        let scope = scope.clone();
        let db_path = self.db_path.clone();
        let heal_generation = self.heal_generation.clone();

        tokio::task::spawn_blocking(move || -> Result<MemoryEnumerationPage, MemoryStoreError> {
            let conn = open_connection(&db_path)?;
            if scope_is_tombstoned(&conn, scope.session_id())? {
                return Ok(MemoryEnumerationPage {
                    records: Vec::new(),
                    next_offset: None,
                });
            }
            // Heal first: old-binary rows with a NULL projection cell must be
            // visible to the scoped page SELECT below.
            backfill_null_session_ids(&conn, &heal_generation)?;

            // Page over RAW scope rows in durable-id order. One extra row is
            // fetched purely to learn whether more raw rows remain; it is
            // never decoded or returned. Clamping to i64::MAX is lossless:
            // SQLite cannot hold more rows than that, so no reachable row is
            // ever excluded by the clamp.
            let fetch_limit = i64::try_from(request.limit.saturating_add(1)).unwrap_or(i64::MAX);
            let fetch_offset = i64::try_from(request.offset).unwrap_or(i64::MAX);

            let mut raw_rows: Vec<(i64, Option<Vec<u8>>, Vec<u8>)> = Vec::new();
            {
                let mut stmt = conn
                    .prepare(
                        "SELECT m.point_id, t.content, m.metadata_json \
                         FROM memory_metadata m \
                         LEFT JOIN memory_text t ON t.point_id = m.point_id \
                         WHERE m.session_id = ?1 \
                         ORDER BY m.point_id ASC \
                         LIMIT ?2 OFFSET ?3",
                    )
                    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                let mapped = stmt
                    .query_map(
                        params![scope.session_id().to_string(), fetch_limit, fetch_offset],
                        |row| {
                            Ok((
                                row.get::<_, i64>(0)?,
                                row.get::<_, Option<Vec<u8>>>(1)?,
                                row.get::<_, Vec<u8>>(2)?,
                            ))
                        },
                    )
                    .map_err(|e| MemoryStoreError::Storage(e.to_string()))?;
                for row in mapped {
                    raw_rows.push(row.map_err(|e| MemoryStoreError::Storage(e.to_string()))?);
                }
            }

            let more_raw_rows_remain = raw_rows.len() > request.limit;
            raw_rows.truncate(request.limit);
            let rows_scanned = raw_rows.len();

            let mut records = Vec::new();
            for (point_id, content, metadata_json) in raw_rows {
                // Fail closed on divergent/corrupt durable rows: enumeration
                // never silently skips a row it cannot serve. A metadata row
                // without its text row is index/store divergence; undecodable
                // text bytes are typed corruption.
                let content = match content {
                    Some(bytes) => decode_memory_text(point_id, bytes)?,
                    None => return Err(MemoryStoreError::IndexDivergence { point_id }),
                };
                let metadata: MemoryMetadata = serde_json::from_slice(&metadata_json)
                    .map_err(|e| MemoryStoreError::Embedding(e.to_string()))?;
                // Post-deserialize filters on typed metadata; filtered rows
                // still count toward the raw-row offset.
                if !request.admits(&metadata) {
                    continue;
                }
                records.push(MemoryRecord { content, metadata });
            }

            let next_offset =
                more_raw_rows_remain.then(|| request.offset.saturating_add(rows_scanned));

            Ok(MemoryEnumerationPage {
                records,
                next_offset,
            })
        })
        .await
        .map_err(|e| MemoryStoreError::TaskJoin(format!("enumerate task join failed: {e}")))?
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::memory::{
        MemoryIndexBatch, MemoryIndexRequest, MemoryIndexScope, MemoryMetadata, MemorySource,
        MessageRange,
    };
    use meerkat_core::types::SessionId;
    use std::time::Duration;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tempfile::TempDir;

    fn meta(session_id: &SessionId) -> MemoryMetadata {
        MemoryMetadata {
            session_id: session_id.clone(),
            source: MemorySource::Compaction {
                source_range: MessageRange::single(0),
            },
            indexed_at: SystemTime::now(),
        }
    }

    fn request(content: impl Into<String>, session_id: &SessionId) -> MemoryIndexRequest {
        MemoryIndexRequest::new(
            MemoryIndexScope::for_session(session_id.clone()),
            meerkat_core::MemoryIndexableContent::Indexable(content.into()),
            meta(session_id),
        )
        .unwrap()
    }

    fn request_with(
        content: impl Into<String>,
        session_id: &SessionId,
        source_range: MessageRange,
        indexed_at: SystemTime,
    ) -> MemoryIndexRequest {
        MemoryIndexRequest::new(
            MemoryIndexScope::for_session(session_id.clone()),
            meerkat_core::MemoryIndexableContent::Indexable(content.into()),
            MemoryMetadata {
                session_id: session_id.clone(),
                source: MemorySource::Compaction { source_range },
                indexed_at,
            },
        )
        .unwrap()
    }

    fn enumeration(limit: usize, offset: usize) -> MemoryEnumerationRequest {
        MemoryEnumerationRequest {
            limit,
            offset,
            source_overlap: None,
            indexed_after: None,
        }
    }

    /// Create a pre-`session_id` durable file by hand: the original two-table
    /// schema with old-shape column-list INSERTs, exactly as a pre-migration
    /// binary would leave it.
    fn create_pre_migration_db(db_path: &std::path::Path, rows: &[(i64, &SessionId, &str)]) {
        let conn = Connection::open(db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE memory_metadata (
                 point_id INTEGER PRIMARY KEY,
                 metadata_json BLOB NOT NULL
             );
             CREATE TABLE memory_text (
                 point_id INTEGER PRIMARY KEY,
                 content BLOB NOT NULL
             )",
        )
        .unwrap();
        for (point_id, session_id, text) in rows {
            let meta_json = serde_json::to_vec(&meta(session_id)).unwrap();
            conn.execute(
                "INSERT INTO memory_metadata (point_id, metadata_json) VALUES (?1, ?2)",
                params![point_id, meta_json],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO memory_text (point_id, content) VALUES (?1, ?2)",
                params![point_id, text.as_bytes()],
            )
            .unwrap();
        }
    }

    /// Insert a row the way an old (pre-migration) binary would after the
    /// schema migrated: an explicit column-list INSERT leaving the projection
    /// column NULL.
    fn insert_old_binary_row(
        db_path: &std::path::Path,
        point_id: i64,
        session_id: &SessionId,
        text: &str,
    ) {
        let conn = Connection::open(db_path).unwrap();
        let meta_json = serde_json::to_vec(&meta(session_id)).unwrap();
        conn.execute(
            "INSERT INTO memory_metadata (point_id, metadata_json) VALUES (?1, ?2)",
            params![point_id, meta_json],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO memory_text (point_id, content) VALUES (?1, ?2)",
            params![point_id, text.as_bytes()],
        )
        .unwrap();
    }

    fn query_i64(db_path: &std::path::Path, sql: &str) -> i64 {
        let conn = Connection::open(db_path).unwrap();
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn compaction_projection(
        session_id: &SessionId,
        parent_revision: &str,
        revision: &str,
    ) -> CompactionProjectionId {
        compaction_projection_with_actor(session_id, parent_revision, revision, "memory-stage-test")
    }

    fn compaction_projection_with_actor(
        session_id: &SessionId,
        parent_revision: &str,
        revision: &str,
        actor: &str,
    ) -> CompactionProjectionId {
        serde_json::from_value(serde_json::json!({
            "session_id": session_id,
            "parent_revision": parent_revision,
            "revision": revision,
            "commit_fingerprint": format!("sha256:test-fixture-{actor}"),
        }))
        .expect("persisted compaction projection fixture")
    }

    async fn wait_for_pause(pause: &Arc<BlockingMutationPause>) {
        let pause = Arc::clone(pause);
        tokio::task::spawn_blocking(move || {
            pause.reached.wait();
        })
        .await
        .unwrap();
    }

    async fn release_pause(pause: &Arc<BlockingMutationPause>) {
        let pause = Arc::clone(pause);
        tokio::task::spawn_blocking(move || {
            pause.release.wait();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn durable_compaction_stage_is_invisible_across_reopen_and_finalize_is_idempotent() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let projection = compaction_projection(&session_id, "parent-a", "revision-a");
        let scope = MemorySearchScope::for_session(session_id.clone());

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            let receipt = store
                .stage_compaction_batch(
                    projection.clone(),
                    MemoryIndexBatch::single(request("invisible staged memory", &session_id)),
                )
                .await
                .unwrap();
            assert_eq!(receipt.staged_entries, 1);
            assert!(
                store
                    .enumerate_scoped(&scope, enumeration(10, 0))
                    .await
                    .unwrap()
                    .records
                    .is_empty(),
                "a staged batch must not be visible in-process"
            );
        }

        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        assert!(
            store
                .enumerate_scoped(&scope, enumeration(10, 0))
                .await
                .unwrap()
                .records
                .is_empty(),
            "a cold reopen must not publish an uncommitted stage"
        );
        let reconcile = store
            .reconcile_compaction_stages(
                &MemoryOwner::canonical_session(session_id.clone()),
                std::slice::from_ref(&projection),
            )
            .await
            .unwrap();
        assert_eq!(reconcile.retained_committed, 1);
        assert_eq!(reconcile.aborted_orphans, 0);

        store.finalize_compaction_batch(&projection).await.unwrap();
        store.finalize_compaction_batch(&projection).await.unwrap();
        let page = store
            .enumerate_scoped(&scope, enumeration(10, 0))
            .await
            .unwrap();
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].content, "invisible staged memory");

        // Finalized tombstones retain the exact payload digest: an identical
        // retry is accepted, while a conflicting reuse of the rewrite id is
        // rejected without adding a second visible row.
        store
            .stage_compaction_batch(
                projection.clone(),
                MemoryIndexBatch::single(request("invisible staged memory", &session_id)),
            )
            .await
            .unwrap();
        let conflict = store
            .stage_compaction_batch(
                projection,
                MemoryIndexBatch::single(request("conflicting retry", &session_id)),
            )
            .await
            .unwrap_err();
        assert!(
            conflict
                .to_string()
                .contains("conflicting durable compaction stage")
        );
        assert_eq!(
            store
                .enumerate_scoped(&scope, enumeration(10, 0))
                .await
                .unwrap()
                .records
                .len(),
            1
        );
    }

    /// The reporting finalization answers exactly the records it published,
    /// as a scoped enumeration then reads them (content and metadata, in
    /// order). A second finalization of the same stage publishes and answers
    /// nothing, and so does one of a dropped scope.
    #[tokio::test]
    async fn the_reporting_finalization_answers_exactly_what_it_published() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let projection = compaction_projection(&session_id, "parent-report", "revision-report");
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        let indexed_at = UNIX_EPOCH + Duration::from_secs(30);
        store
            .stage_compaction_batch(
                projection.clone(),
                MemoryIndexBatch::new(
                    MemoryIndexScope::for_session(session_id.clone()),
                    vec![
                        request_with(
                            "first discard",
                            &session_id,
                            MessageRange::new(0, 2).unwrap(),
                            indexed_at,
                        ),
                        request_with(
                            "second discard",
                            &session_id,
                            MessageRange::new(2, 3).unwrap(),
                            indexed_at,
                        ),
                    ],
                )
                .unwrap(),
            )
            .await
            .unwrap();

        let published = store
            .finalize_compaction_batch_reporting(&projection)
            .await
            .expect("the reporting finalization publishes the stage");
        let page = store
            .enumerate_scoped(&scope, enumeration(10, 0))
            .await
            .unwrap();
        assert_eq!(
            published
                .iter()
                .map(|record| record.content.as_str())
                .collect::<Vec<_>>(),
            page.records
                .iter()
                .map(|record| record.content.as_str())
                .collect::<Vec<_>>(),
            "the answered records are the published records, in order"
        );
        assert_eq!(published.len(), 2, "both entries are answered");
        for (answered, read) in published.iter().zip(&page.records) {
            assert_eq!(answered.metadata.session_id, read.metadata.session_id);
            assert_eq!(answered.metadata.source, read.metadata.source);
            assert_eq!(answered.metadata.indexed_at, read.metadata.indexed_at);
        }

        let again = store
            .finalize_compaction_batch_reporting(&projection)
            .await
            .unwrap();
        assert!(
            again.is_empty(),
            "a finalized stage publishes nothing again"
        );
        assert_eq!(
            store
                .enumerate_scoped(&scope, enumeration(10, 0))
                .await
                .unwrap()
                .records
                .len(),
            2,
            "the second finalization added no row"
        );

        let dropped_session = SessionId::new();
        let dropped = compaction_projection(&dropped_session, "parent-drop", "revision-drop");
        store
            .stage_compaction_batch(
                dropped.clone(),
                MemoryIndexBatch::single(request("dropped discard", &dropped_session)),
            )
            .await
            .unwrap();
        store
            .drop_scope(&MemoryOwner::canonical_session(dropped_session))
            .await
            .unwrap();
        assert!(
            store
                .finalize_compaction_batch_reporting(&dropped)
                .await
                .unwrap()
                .is_empty(),
            "a dropped scope publishes nothing"
        );
    }

    #[tokio::test]
    async fn dropped_stage_await_retries_same_rewrite_with_new_timestamp_idempotently() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let first_projection =
            compaction_projection(&session_id, "parent-cancel", "revision-cancel");
        let retry_projection =
            compaction_projection(&session_id, "parent-cancel", "revision-cancel");
        assert_eq!(first_projection, retry_projection);
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = Arc::new(HnswMemoryStore::open(&memory_dir).unwrap());
        let first_timestamp = UNIX_EPOCH + Duration::from_secs(10);
        let retry_timestamp = UNIX_EPOCH + Duration::from_secs(20);
        let pause = store.arm_stage_commit_pause();
        let stage_store = Arc::clone(&store);
        let stage_session = session_id.clone();
        let stage = tokio::spawn(async move {
            stage_store
                .stage_compaction_batch(
                    first_projection,
                    MemoryIndexBatch::single(request_with(
                        "recover after cancellation",
                        &stage_session,
                        MessageRange::single(0),
                        first_timestamp,
                    )),
                )
                .await
        });
        wait_for_pause(&pause).await;
        stage.abort();
        assert!(stage.await.unwrap_err().is_cancelled());
        release_pause(&pause).await;

        assert!(
            store
                .enumerate_scoped(&scope, enumeration(10, 0))
                .await
                .unwrap()
                .records
                .is_empty()
        );

        // The retry carries a newly minted commit/index timestamp but the
        // same semantic rewrite and payload. It must match the durable first
        // stage rather than conflict or duplicate it.
        store
            .stage_compaction_batch(
                retry_projection.clone(),
                MemoryIndexBatch::single(request_with(
                    "recover after cancellation",
                    &session_id,
                    MessageRange::single(0),
                    retry_timestamp,
                )),
            )
            .await
            .unwrap();
        store
            .finalize_compaction_batch(&retry_projection)
            .await
            .unwrap();
        let page = store
            .enumerate_scoped(&scope, enumeration(10, 0))
            .await
            .unwrap();
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].content, "recover after cancellation");
        assert_eq!(page.records[0].metadata.indexed_at, first_timestamp);
    }

    #[tokio::test]
    async fn cancelled_finalize_cannot_overwrite_a_newer_live_index() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let projection = compaction_projection(&session_id, "parent-finalize", "revision-finalize");
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = Arc::new(HnswMemoryStore::open(&memory_dir).unwrap());
        store
            .stage_compaction_batch(
                projection.clone(),
                MemoryIndexBatch::single(request("compaction publication", &session_id)),
            )
            .await
            .unwrap();

        let pause = store.arm_finalize_publish_pause();
        let finalize_store = Arc::clone(&store);
        let finalize =
            tokio::spawn(
                async move { finalize_store.finalize_compaction_batch(&projection).await },
            );
        wait_for_pause(&pause).await;
        finalize.abort();
        assert!(finalize.await.unwrap_err().is_cancelled());

        let index_store = Arc::clone(&store);
        let index_session = session_id.clone();
        let mut concurrent_index = tokio::spawn(async move {
            index_store
                .index_scoped(request("newer concurrent memory", &index_session))
                .await
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut concurrent_index)
                .await
                .is_err(),
            "detached finalization must retain the publication lock"
        );
        release_pause(&pause).await;
        concurrent_index.await.unwrap().unwrap();

        let page = store
            .enumerate_scoped(&scope, enumeration(10, 0))
            .await
            .unwrap();
        assert_eq!(page.records.len(), 2);
        let results = store.search(&scope, "memory", 10).await.unwrap();
        let contents = results
            .iter()
            .map(|result| result.content.as_str())
            .collect::<std::collections::HashSet<_>>();
        assert!(contents.contains("compaction publication"));
        assert!(contents.contains("newer concurrent memory"));
    }

    #[tokio::test]
    async fn scope_drop_serializes_with_finalize_and_retains_deletion_tombstone() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let projection = compaction_projection(&session_id, "parent-drop", "revision-drop");
        let owner = MemoryOwner::canonical_session(session_id.clone());
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = Arc::new(HnswMemoryStore::open(&memory_dir).unwrap());
        store
            .stage_compaction_batch(
                projection.clone(),
                MemoryIndexBatch::single(request("must not resurrect", &session_id)),
            )
            .await
            .unwrap();

        let pause = store.arm_finalize_publish_pause();
        let finalize_store = Arc::clone(&store);
        let finalize_projection = projection.clone();
        let finalize = tokio::spawn(async move {
            finalize_store
                .finalize_compaction_batch(&finalize_projection)
                .await
        });
        wait_for_pause(&pause).await;

        let drop_store = Arc::clone(&store);
        let mut drop_task = tokio::spawn(async move { drop_store.drop_scope(&owner).await });
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut drop_task)
                .await
                .is_err(),
            "scope drop must serialize behind the detached finalizer"
        );
        release_pause(&pause).await;
        finalize.await.unwrap().unwrap();
        let receipt = drop_task.await.unwrap().unwrap();
        assert_eq!(receipt.dropped_entries, 1);
        assert!(
            store
                .enumerate_scoped(&scope, enumeration(10, 0))
                .await
                .unwrap()
                .records
                .is_empty()
        );
        let finalized_after_drop = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(finalized_after_drop.indexed_entries, 0);
        let restaged = store
            .stage_compaction_batch(
                projection.clone(),
                MemoryIndexBatch::single(request("must still not resurrect", &session_id)),
            )
            .await
            .unwrap();
        assert_eq!(restaged.staged_entries, 0);
        let reconciled = store
            .reconcile_compaction_stages(
                &MemoryOwner::canonical_session(session_id.clone()),
                std::slice::from_ref(&projection),
            )
            .await
            .unwrap();
        assert_eq!(reconciled, CompactionStageReconcileReceipt::default());
    }

    #[tokio::test]
    async fn dropped_scope_acks_pending_outbox_and_stale_stage_across_reopen() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let owner = MemoryOwner::canonical_session(session_id.clone());
        let scope = MemorySearchScope::for_session(session_id.clone());
        let projection = compaction_projection(&session_id, "parent-pending", "revision-pending");

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            store
                .stage_compaction_batch(
                    projection.clone(),
                    MemoryIndexBatch::single(request("pending outbox payload", &session_id)),
                )
                .await
                .unwrap();
            let dropped = store.drop_scope(&owner).await.unwrap();
            assert_eq!(dropped.dropped_entries, 0);

            // `projection` models a RuntimeStore row that committed before the
            // session deletion. Reconcile + finalize must both acknowledge it
            // without publishing, so RuntimeStore can clear that pending row.
            let reconciled = store
                .reconcile_compaction_stages(&owner, std::slice::from_ref(&projection))
                .await
                .unwrap();
            assert_eq!(reconciled, CompactionStageReconcileReceipt::default());
            assert_eq!(
                store
                    .finalize_compaction_batch(&projection)
                    .await
                    .unwrap()
                    .indexed_entries,
                0
            );
            assert_eq!(
                store
                    .stage_compaction_batch(
                        projection.clone(),
                        MemoryIndexBatch::single(request("stale restage", &session_id)),
                    )
                    .await
                    .unwrap()
                    .staged_entries,
                0
            );
            assert_eq!(
                store
                    .index_scoped(request("stale direct publication", &session_id))
                    .await
                    .unwrap()
                    .indexed_entries,
                0
            );
        }

        let conn = Connection::open(&db_path).unwrap();
        let tombstones: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM memory_scope_tombstone WHERE session_id = ?1",
                params![session_id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tombstones, 1, "scope tombstone must survive close/reopen");
        drop(conn);

        let reopened = HnswMemoryStore::open(&memory_dir).unwrap();
        assert_eq!(
            reopened
                .reconcile_compaction_stages(&owner, std::slice::from_ref(&projection))
                .await
                .unwrap(),
            CompactionStageReconcileReceipt::default()
        );
        assert_eq!(
            reopened
                .finalize_compaction_batch(&projection)
                .await
                .unwrap()
                .indexed_entries,
            0
        );
        assert!(
            reopened
                .enumerate_scoped(&scope, enumeration(10, 0))
                .await
                .unwrap()
                .records
                .is_empty()
        );
        assert!(
            reopened
                .search(&scope, "payload", 10)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn cross_instance_drop_wins_after_finalize_commit_before_live_publish() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let owner = MemoryOwner::canonical_session(session_id.clone());
        let scope = MemorySearchScope::for_session(session_id.clone());
        let projection = compaction_projection(
            &session_id,
            "parent-cross-instance",
            "revision-cross-instance",
        );
        let finalizing = Arc::new(HnswMemoryStore::open(&memory_dir).unwrap());
        finalizing
            .stage_compaction_batch(
                projection.clone(),
                MemoryIndexBatch::single(request("cross-instance stale index", &session_id)),
            )
            .await
            .unwrap();

        let pause = finalizing.arm_finalize_publish_pause();
        let finalizing_task_store = Arc::clone(&finalizing);
        let finalize_projection = projection.clone();
        let finalize_task = tokio::spawn(async move {
            finalizing_task_store
                .finalize_compaction_batch(&finalize_projection)
                .await
        });
        wait_for_pause(&pause).await;

        // A distinct store instance has a distinct process-local publication
        // lock. Its SQLite tombstone/delete transaction must still win after
        // the first instance committed rows but before it publishes its cached
        // HNSW rebuild.
        let deleting = HnswMemoryStore::open(&memory_dir).unwrap();
        let deleted = tokio::time::timeout(Duration::from_secs(1), deleting.drop_scope(&owner))
            .await
            .expect("cross-instance drop must not wait on another instance's live-index lock")
            .unwrap();
        assert_eq!(deleted.dropped_entries, 1);
        release_pause(&pause).await;
        assert_eq!(
            finalize_task.await.unwrap().unwrap().indexed_entries,
            1,
            "the overlapping finalizer may acknowledge its pre-delete commit"
        );

        assert!(
            finalizing
                .search(&scope, "stale", 10)
                .await
                .unwrap()
                .is_empty(),
            "durable tombstone must fence a stale cached index published after deletion"
        );
        assert_eq!(
            finalizing
                .finalize_compaction_batch(&projection)
                .await
                .unwrap()
                .indexed_entries,
            0
        );
        assert_eq!(
            finalizing
                .stage_compaction_batch(
                    projection,
                    MemoryIndexBatch::single(request("stale replay", &session_id)),
                )
                .await
                .unwrap()
                .staged_entries,
            0
        );
    }

    #[tokio::test]
    async fn empty_authority_reconciliation_aborts_only_unfinalized_orphans() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let projection = compaction_projection(&session_id, "parent-orphan", "revision-orphan");
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .stage_compaction_batch(
                projection.clone(),
                MemoryIndexBatch::single(request("must stay invisible", &session_id)),
            )
            .await
            .unwrap();

        let receipt = store
            .reconcile_compaction_stages(&MemoryOwner::canonical_session(session_id.clone()), &[])
            .await
            .unwrap();
        assert_eq!(receipt.retained_committed, 0);
        assert_eq!(receipt.aborted_orphans, 1);
        let missing = store
            .finalize_compaction_batch(&projection)
            .await
            .unwrap_err();
        assert!(
            missing
                .to_string()
                .contains("missing durable compaction stage")
        );
        assert!(
            store
                .enumerate_scoped(
                    &MemorySearchScope::for_session(session_id),
                    enumeration(10, 0),
                )
                .await
                .unwrap()
                .records
                .is_empty()
        );
    }

    #[tokio::test]
    async fn reconciliation_distinguishes_semantic_commits_with_the_same_content_edge() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let committed = compaction_projection_with_actor(
            &session_id,
            "shared-parent",
            "shared-revision",
            "committed-actor",
        );
        let orphan = compaction_projection_with_actor(
            &session_id,
            "shared-parent",
            "shared-revision",
            "orphan-actor",
        );
        assert_ne!(committed, orphan);
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .stage_compaction_batch(
                committed.clone(),
                MemoryIndexBatch::single(request("committed projection", &session_id)),
            )
            .await
            .unwrap();
        store
            .stage_compaction_batch(
                orphan.clone(),
                MemoryIndexBatch::single(request("orphan projection", &session_id)),
            )
            .await
            .unwrap();

        let receipt = store
            .reconcile_compaction_stages(
                &MemoryOwner::canonical_session(session_id.clone()),
                std::slice::from_ref(&committed),
            )
            .await
            .unwrap();
        assert_eq!(receipt.retained_committed, 1);
        assert_eq!(receipt.aborted_orphans, 1);
        store.finalize_compaction_batch(&committed).await.unwrap();
        assert!(store.finalize_compaction_batch(&orphan).await.is_err());
        let page = store
            .enumerate_scoped(
                &MemorySearchScope::for_session(session_id),
                enumeration(10, 0),
            )
            .await
            .unwrap();
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].content, "committed projection");
    }

    /// The text of one fixture entry. Its group's word and six words drawn
    /// from a small shared vocabulary put the entries near and far from one
    /// another by degrees, as real text is: entries that are all equally far
    /// apart leave the index a graph too sparse to search. Three words no
    /// other entry has make every entry the nearest neighbour of its own
    /// text.
    fn entry_text(group: &str, index: usize) -> String {
        const VOCABULARY: [&str; 16] = [
            "deploy", "release", "review", "ledger", "schedule", "budget", "roster", "evidence",
            "incident", "runbook", "handoff", "backlog", "metric", "rollout", "audit", "digest",
        ];
        let mut state = group.bytes().fold(
            u64::try_from(index).unwrap_or(u64::MAX).wrapping_add(1),
            |state, byte| state.wrapping_mul(31).wrapping_add(u64::from(byte)),
        );
        let mut text = format!("{group} {group}{index}a {group}{index}b {group}{index}c");
        for _ in 0..6 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            text.push(' ');
            text.push_str(VOCABULARY[usize::try_from(state >> 60).unwrap_or(0)]);
        }
        text
    }

    /// `count` entries of one group, as one batch of the session's scope.
    fn entry_batch(session_id: &SessionId, group: &str, count: usize) -> MemoryIndexBatch {
        MemoryIndexBatch::new(
            MemoryIndexScope::for_session(session_id.clone()),
            (0..count)
                .map(|index| request(entry_text(group, index), session_id))
                .collect(),
        )
        .unwrap()
    }

    /// Write `rows` entries of one group straight into the database, as a
    /// store that held them before this process started left them. No index
    /// is built.
    fn fill_scope_durably(
        db_path: &std::path::Path,
        session_id: &SessionId,
        group: &str,
        rows: usize,
    ) {
        let mut conn = Connection::open(db_path).unwrap();
        let first: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(point_id) + 1, 0) FROM memory_metadata",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let metadata_json = serde_json::to_vec(&meta(session_id)).unwrap();
        let session_param = session_id.to_string();
        let tx = conn.transaction().unwrap();
        {
            let mut insert_metadata = tx
                .prepare(
                    "INSERT INTO memory_metadata (point_id, metadata_json, session_id) \
                     VALUES (?1, ?2, ?3)",
                )
                .unwrap();
            let mut insert_text = tx
                .prepare("INSERT INTO memory_text (point_id, content) VALUES (?1, ?2)")
                .unwrap();
            for row in 0..rows {
                let point_id = first + i64::try_from(row).unwrap();
                insert_metadata
                    .execute(params![point_id, metadata_json, session_param])
                    .unwrap();
                insert_text
                    .execute(params![point_id, entry_text(group, row).as_bytes()])
                    .unwrap();
            }
        }
        tx.commit().unwrap();
    }

    /// An embedding model that counts the texts it embeds, so a row can state
    /// how much of a scope a publication went through.
    struct CountingEmbeddingModel {
        inner: Box<dyn EmbeddingModel>,
        embedded: std::sync::atomic::AtomicUsize,
    }

    impl CountingEmbeddingModel {
        fn over(inner: impl EmbeddingModel + 'static) -> Arc<Self> {
            Arc::new(Self {
                inner: Box::new(inner),
                embedded: std::sync::atomic::AtomicUsize::new(0),
            })
        }

        /// The texts embedded since the last call.
        fn take_embedded(&self) -> usize {
            self.embedded.swap(0, std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl EmbeddingModel for CountingEmbeddingModel {
        fn dimension(&self) -> usize {
            self.inner.dimension()
        }

        fn embed(&self, text: &str) -> Vec<f32> {
            self.embedded
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.embed(text)
        }
    }

    fn counting_store(
        memory_dir: &std::path::Path,
        model: &Arc<CountingEmbeddingModel>,
    ) -> HnswMemoryStore {
        HnswMemoryStore::open_with_policy(
            memory_dir,
            MemoryRankingPolicy::new(
                Arc::clone(model) as Arc<dyn EmbeddingModel>,
                HnswParams::default(),
            ),
        )
        .unwrap()
    }

    /// What a search answers, in order: each hit's text and score.
    async fn try_answers(
        store: &HnswMemoryStore,
        scope: &MemorySearchScope,
        query: &str,
    ) -> Result<Vec<(String, f32)>, MemoryStoreError> {
        Ok(store
            .search(scope, query, 10)
            .await?
            .into_iter()
            .map(|hit| (hit.content, hit.score))
            .collect())
    }

    async fn answers(
        store: &HnswMemoryStore,
        scope: &MemorySearchScope,
        query: &str,
    ) -> Vec<(String, f32)> {
        try_answers(store, scope, query).await.unwrap()
    }

    /// The text of the nearest entry to `query`.
    async fn nearest(store: &HnswMemoryStore, scope: &MemorySearchScope, query: &str) -> String {
        store
            .search(scope, query, 1)
            .await
            .unwrap()
            .into_iter()
            .next()
            .map(|hit| hit.content)
            .unwrap_or_default()
    }

    /// A finalization's work follows its stage: on a loaded scope it embeds
    /// the stage's entries and nothing the scope already held, and both are
    /// found afterwards.
    #[tokio::test]
    async fn a_finalization_embeds_its_stage_and_not_the_scope() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let model = CountingEmbeddingModel::over(BagOfWordsEmbeddingModel::new(1024));
        let store = counting_store(&memory_dir, &model);
        store
            .index_scoped_batch(entry_batch(&session_id, "earlier", 200))
            .await
            .unwrap();
        assert_eq!(store.hnsw_point_count(), 200, "the scope is loaded");

        let projection = compaction_projection(&session_id, "parent-cost", "revision-cost");
        store
            .stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 20))
            .await
            .unwrap();
        model.take_embedded();
        let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 20);
        assert_eq!(
            model.take_embedded(),
            20,
            "a finalization embeds the entries of its stage, not the rows its scope already holds"
        );
        assert_eq!(store.hnsw_point_count(), 220);
        for (group, index) in [
            ("staged", 0),
            ("staged", 19),
            ("earlier", 0),
            ("earlier", 199),
        ] {
            assert_eq!(
                nearest(&store, &scope, &entry_text(group, index)).await,
                entry_text(group, index)
            );
        }
    }

    /// A finalization of a scope this store has not loaded builds no index:
    /// the rows are durable, and the first use loads the scope from them, the
    /// stage's rows included.
    #[tokio::test]
    async fn a_finalization_of_an_unloaded_scope_builds_no_index() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let model = CountingEmbeddingModel::over(BagOfWordsEmbeddingModel::new(1024));
        {
            let store = counting_store(&memory_dir, &model);
            store
                .index_scoped_batch(entry_batch(&session_id, "earlier", 200))
                .await
                .unwrap();
        }

        let store = counting_store(&memory_dir, &model);
        let projection = compaction_projection(&session_id, "parent-unloaded", "revision-unloaded");
        store
            .stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 20))
            .await
            .unwrap();
        model.take_embedded();
        let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 20);
        assert_eq!(
            model.take_embedded(),
            0,
            "a finalization of an unloaded scope embeds nothing"
        );
        assert_eq!(
            store.hnsw_index_count(),
            0,
            "the scope stays unloaded until its first use"
        );

        assert_eq!(
            nearest(&store, &scope, &entry_text("staged", 7)).await,
            entry_text("staged", 7)
        );
        assert_eq!(
            model.take_embedded(),
            222,
            "the first search embeds every row of the scope once, and its query in each of its \
             two passes: the one that finds the scope unloaded and the one that loads it"
        );
        assert_eq!(store.hnsw_point_count(), 220);
        assert_eq!(
            nearest(&store, &scope, &entry_text("earlier", 123)).await,
            entry_text("earlier", 123)
        );
    }

    /// An entry whose embedding cannot match is a durable row with no point
    /// in the index. The scope still counts as current after it, so the next
    /// finalization embeds its own stage only.
    #[tokio::test]
    async fn unmatchable_entries_leave_a_loaded_scope_current() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let model = CountingEmbeddingModel::over(ZeroForOpaqueModel {
            inner: BagOfWordsEmbeddingModel::new(1024),
        });
        let store = counting_store(&memory_dir, &model);
        store
            .index_scoped_batch(batch(&session_id, &["opaque", "apple pie recipe"]))
            .await
            .unwrap();
        assert_eq!(store.hnsw_point_count(), 1);

        let first = compaction_projection(&session_id, "parent-opaque-a", "revision-opaque-a");
        store
            .stage_compaction_batch(
                first.clone(),
                batch(&session_id, &["opaque", "banana bread recipe"]),
            )
            .await
            .unwrap();
        model.take_embedded();
        store.finalize_compaction_batch(&first).await.unwrap();
        assert_eq!(model.take_embedded(), 2);
        assert_eq!(store.hnsw_point_count(), 2);

        let second = compaction_projection(&session_id, "parent-opaque-b", "revision-opaque-b");
        store
            .stage_compaction_batch(second.clone(), batch(&session_id, &["cherry tart recipe"]))
            .await
            .unwrap();
        store.finalize_compaction_batch(&second).await.unwrap();
        assert_eq!(
            model.take_embedded(),
            1,
            "rows without a point do not make the scope look changed"
        );
        assert_eq!(store.hnsw_point_count(), 3);
        for text in [
            "apple pie recipe",
            "banana bread recipe",
            "cherry tart recipe",
        ] {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
        assert_eq!(
            store
                .enumerate_scoped(&scope, enumeration(10, 0))
                .await
                .unwrap()
                .records
                .len(),
            5,
            "the unmatchable entries are durable rows all the same"
        );
    }

    /// What a publisher reads of a scope before it extends a live index
    /// comes from the scope's index entries alone: the read does not visit
    /// the scope's rows.
    #[test]
    fn the_scope_row_stamp_is_read_from_the_scope_index_alone() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        drop(HnswMemoryStore::open(&memory_dir).unwrap());
        let conn = Connection::open(memory_dir.join("memory.sqlite3")).unwrap();
        let mut explain = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {SCOPE_ROW_STAMP_SQL}"))
            .unwrap();
        let plan = explain
            .query_map(params![SessionId::new().to_string()], |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            plan.len(),
            1,
            "one step, a search of the scope's index: {plan:?}"
        );
        assert!(
            plan[0].contains("USING COVERING INDEX idx_memory_metadata_session_id"),
            "{plan:?}"
        );
    }

    /// What a publisher asks before it judges its live index, whether the
    /// store holds a row of an old binary that nothing has healed, is one
    /// search of the projection's index for NULL: it visits no row of any
    /// scope.
    #[test]
    fn the_probe_for_a_row_of_an_old_binary_searches_the_projection_index_alone() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        drop(HnswMemoryStore::open(&memory_dir).unwrap());
        let conn = Connection::open(memory_dir.join("memory.sqlite3")).unwrap();
        let mut explain = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {LEGACY_ROW_PROBE_SQL}"))
            .unwrap();
        let plan = explain
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            plan.len(),
            1,
            "one step, a search of the projection's index: {plan:?}"
        );
        assert!(
            plan[0].starts_with("SEARCH")
                && plan[0].contains("USING COVERING INDEX idx_memory_metadata_session_id"),
            "{plan:?}"
        );
        assert!(!store_holds_legacy_row(&conn).unwrap());
    }

    /// The fastest of three finalizations of a twenty-entry stage on a loaded
    /// scope of `rows` rows.
    async fn fastest_finalization_on_a_loaded_scope(rows: usize) -> Duration {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        // A light policy: the scope's own load, which this row does not
        // time, stays affordable at ten thousand rows.
        let store = HnswMemoryStore::open_with_policy(
            &memory_dir,
            MemoryRankingPolicy::new(
                Arc::new(BagOfWordsEmbeddingModel::new(64)),
                HnswParams {
                    max_nb_connection: 8,
                    max_layer: 8,
                    ef_construction: 16,
                    ef_search: 16,
                },
            ),
        )
        .unwrap();
        fill_scope_durably(&db_path, &session_id, "earlier", rows);
        // The first search loads the scope.
        store
            .search(&scope, &entry_text("earlier", rows / 2), 1)
            .await
            .unwrap();
        assert_eq!(store.hnsw_point_count(), rows);

        let mut fastest = Duration::MAX;
        for round in 0..3 {
            let projection = compaction_projection(
                &session_id,
                &format!("parent-time-{round}"),
                &format!("revision-time-{round}"),
            );
            store
                .stage_compaction_batch(
                    projection.clone(),
                    entry_batch(&session_id, &format!("staged{round}x"), 20),
                )
                .await
                .unwrap();
            let started = std::time::Instant::now();
            let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
            fastest = fastest.min(started.elapsed());
            assert_eq!(receipt.indexed_entries, 20);
        }
        assert_eq!(store.hnsw_point_count(), rows + 60);
        fastest
    }

    /// A finalization's time does not follow the scope: a stage of twenty
    /// entries takes about as long on a scope of ten thousand rows as on one
    /// of five hundred. The bound is loose, five times the small scope's time
    /// and a quarter of a second, so that a loaded host passes it; a pass
    /// over the large scope's rows takes many times longer. The scopes are
    /// no larger because the row has to load them first.
    #[tokio::test]
    async fn a_finalization_takes_no_longer_on_a_large_scope() {
        let small = fastest_finalization_on_a_loaded_scope(500).await;
        let large = fastest_finalization_on_a_loaded_scope(10_000).await;
        assert!(
            large <= small * 5 + Duration::from_millis(250),
            "a twenty-entry finalization took {large:?} on a scope of 10,000 rows and {small:?} on one of 500"
        );
    }

    /// After a finalization the store answers searches exactly as a store
    /// that builds its index from the database does: the same hits with the
    /// same scores in the same order, for queries that land on the stages'
    /// entries, on earlier ones and across both. Each probed entry is the
    /// first hit of its own text.
    ///
    /// The index library draws a point's level from a fixed seed, so the same
    /// rows inserted in the same order build the same graph: a live index
    /// extended in id order and one rebuilt in id order do not differ.
    #[tokio::test]
    async fn a_finalization_answers_searches_as_a_rebuild_from_the_database_does() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped_batch(entry_batch(&session_id, "earlier", 80))
            .await
            .unwrap();
        // Two stages, so the second finalization extends an index the first
        // one already extended.
        for (name, count) in [("staged", 16), ("later", 8)] {
            let projection = compaction_projection(
                &session_id,
                &format!("parent-{name}"),
                &format!("revision-{name}"),
            );
            store
                .stage_compaction_batch(projection.clone(), entry_batch(&session_id, name, count))
                .await
                .unwrap();
            let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
            assert_eq!(receipt.indexed_entries, count);
        }
        assert_eq!(store.hnsw_point_count(), 104);

        // A store opened on the same files builds its index from the database.
        let rebuilt = HnswMemoryStore::open(&memory_dir).unwrap();
        let general = [
            "staged".to_string(),
            "earlier".to_string(),
            "later staged earlier".to_string(),
            format!("{} {}", entry_text("staged", 3), entry_text("earlier", 57)),
            "no entry holds any of these words".to_string(),
        ];
        for query in &general {
            assert_eq!(
                answers(&store, &scope, query).await,
                answers(&rebuilt, &scope, query).await,
                "query {query:?}"
            );
        }
        // Every entry of both stages and every fourth earlier one, by its own
        // text: found first, and answered as the rebuilt store answers it.
        let own_texts = (0..80)
            .step_by(4)
            .map(|index| entry_text("earlier", index))
            .chain((0..16).map(|index| entry_text("staged", index)))
            .chain((0..8).map(|index| entry_text("later", index)));
        for query in own_texts {
            let answered = answers(&store, &scope, &query).await;
            assert_eq!(
                answered.first().map(|(text, _score)| text),
                Some(&query),
                "an entry is the first hit of its own text"
            );
            assert_eq!(
                answered,
                answers(&rebuilt, &scope, &query).await,
                "query {query:?}"
            );
        }
        assert_eq!(rebuilt.hnsw_point_count(), 104);
    }

    /// A finalization that stops after its transaction and before it updates
    /// the live index, as a process that died there, leaves a store that
    /// answers after a reopen as the completed finalization does.
    #[tokio::test]
    async fn a_finalization_interrupted_before_its_index_update_answers_the_same_after_a_reopen() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let projection =
            compaction_projection(&session_id, "parent-interrupted", "revision-interrupted");
        let store = Arc::new(HnswMemoryStore::open(&memory_dir).unwrap());
        store
            .index_scoped_batch(entry_batch(&session_id, "earlier", 60))
            .await
            .unwrap();
        store
            .stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 20))
            .await
            .unwrap();

        let pause = store.arm_finalize_publish_pause();
        let finalizing = Arc::clone(&store);
        let finalize_projection = projection.clone();
        let finalize = tokio::spawn(async move {
            finalizing
                .finalize_compaction_batch(&finalize_projection)
                .await
        });
        wait_for_pause(&pause).await;

        // A store opened on the same files now is the reopen after that
        // death: the transaction is committed, no live index was updated.
        // What it answers is read here and judged after the paused
        // finalization is released, so a failed expectation cannot leave it
        // paused.
        let mut queries = vec!["staged".to_string(), "earlier staged".to_string()];
        queries.extend((0..20).map(|index| entry_text("staged", index)));
        queries.extend((0..60).step_by(7).map(|index| entry_text("earlier", index)));
        let mut after_reopen = Vec::new();
        let mut rows_after_reopen = None;
        if let Ok(reopened) = HnswMemoryStore::open(&memory_dir) {
            for query in &queries {
                after_reopen.push(try_answers(&reopened, &scope, query).await);
            }
            rows_after_reopen = reopened
                .enumerate_scoped(&scope, enumeration(200, 0))
                .await
                .ok()
                .map(|page| page.records.len());
        }

        release_pause(&pause).await;
        assert_eq!(finalize.await.unwrap().unwrap().indexed_entries, 20);
        assert_eq!(rows_after_reopen, Some(80));
        assert_eq!(after_reopen.len(), queries.len());
        for (query, reopened_answer) in queries.iter().zip(after_reopen) {
            let reopened_answer = reopened_answer.unwrap();
            if query.starts_with("staged staged") {
                assert_eq!(
                    reopened_answer.first().map(|(text, _score)| text),
                    Some(query),
                    "the reopened store finds the stage's entry by its own text"
                );
            }
            assert_eq!(
                answers(&store, &scope, query).await,
                reopened_answer,
                "query {query:?}"
            );
        }
    }

    /// A live index that another store's writes left behind is not extended:
    /// the finalization builds it from the database again, so the other
    /// store's rows are found too.
    #[tokio::test]
    async fn a_finalization_rebuilds_a_scope_another_store_wrote_to() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped_batch(entry_batch(&session_id, "earlier", 40))
            .await
            .unwrap();

        let other = HnswMemoryStore::open(&memory_dir).unwrap();
        other
            .index_scoped_batch(entry_batch(&session_id, "foreign", 10))
            .await
            .unwrap();
        assert_eq!(
            store.hnsw_point_count(),
            40,
            "this store's live index has not seen the other store's rows"
        );

        let projection = compaction_projection(&session_id, "parent-foreign", "revision-foreign");
        store
            .stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 20))
            .await
            .unwrap();
        store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(store.hnsw_point_count(), 70);
        for (group, index) in [("earlier", 3), ("foreign", 4), ("staged", 5)] {
            assert_eq!(
                nearest(&store, &scope, &entry_text(group, index)).await,
                entry_text(group, index)
            );
        }
    }

    /// The same holds for a batch indexed directly: a live index that
    /// another store's writes left behind is built from the database again,
    /// not extended, so the other store's rows are found.
    #[tokio::test]
    async fn a_batch_rebuilds_a_scope_another_store_wrote_to() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped_batch(entry_batch(&session_id, "earlier", 40))
            .await
            .unwrap();

        let other = HnswMemoryStore::open(&memory_dir).unwrap();
        other
            .index_scoped_batch(entry_batch(&session_id, "foreign", 10))
            .await
            .unwrap();
        assert_eq!(store.hnsw_point_count(), 40);

        let receipt = store
            .index_scoped_batch(entry_batch(&session_id, "fresh", 5))
            .await
            .unwrap();
        assert_eq!(receipt.indexed_entries, 5);
        assert_eq!(
            store.hnsw_point_count(),
            55,
            "the batch found the index behind the scope's rows and built it again"
        );
        for (group, index) in [("earlier", 3), ("foreign", 4), ("fresh", 2)] {
            assert_eq!(
                nearest(&store, &scope, &entry_text(group, index)).await,
                entry_text(group, index)
            );
        }
    }

    /// A stage another store finalized is finalized already for this one:
    /// its own finalization moves nothing and brings its live index up to
    /// the rows.
    #[tokio::test]
    async fn a_repeated_finalization_reaches_an_index_the_first_one_did_not() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped_batch(entry_batch(&session_id, "earlier", 40))
            .await
            .unwrap();
        let projection = compaction_projection(&session_id, "parent-repeat", "revision-repeat");
        store
            .stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 20))
            .await
            .unwrap();

        let other = HnswMemoryStore::open(&memory_dir).unwrap();
        assert_eq!(
            other
                .finalize_compaction_batch_reporting(&projection)
                .await
                .unwrap()
                .len(),
            20
        );
        assert_eq!(store.hnsw_point_count(), 40);

        let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 20);
        assert_eq!(store.hnsw_point_count(), 60);
        assert_eq!(
            store
                .enumerate_scoped(&scope, enumeration(200, 0))
                .await
                .unwrap()
                .records
                .len(),
            60,
            "the repeated finalization added no row"
        );
        for (group, index) in [("earlier", 11), ("staged", 0), ("staged", 19)] {
            assert_eq!(
                nearest(&store, &scope, &entry_text(group, index)).await,
                entry_text(group, index)
            );
        }
    }

    /// A drop of the scope by another store, committed between a
    /// finalization's transaction and its update of a loaded live index,
    /// wins: the finalizing store serves nothing of the scope afterwards.
    #[tokio::test]
    async fn a_drop_by_another_store_wins_over_a_loaded_scope_finalization() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let owner = MemoryOwner::canonical_session(session_id.clone());
        let scope = MemorySearchScope::for_session(session_id.clone());
        let projection = compaction_projection(&session_id, "parent-dropped", "revision-dropped");
        let finalizing = Arc::new(HnswMemoryStore::open(&memory_dir).unwrap());
        finalizing
            .index_scoped_batch(entry_batch(&session_id, "earlier", 40))
            .await
            .unwrap();
        finalizing
            .stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 20))
            .await
            .unwrap();

        let pause = finalizing.arm_finalize_publish_pause();
        let finalizing_task_store = Arc::clone(&finalizing);
        let finalize_projection = projection.clone();
        let finalize_task = tokio::spawn(async move {
            finalizing_task_store
                .finalize_compaction_batch(&finalize_projection)
                .await
        });
        wait_for_pause(&pause).await;

        // Judged after the paused finalization is released, so a failed
        // expectation cannot leave it paused.
        let dropped = match HnswMemoryStore::open(&memory_dir) {
            Ok(deleting) => deleting.drop_scope(&owner).await,
            Err(error) => Err(error),
        };
        release_pause(&pause).await;
        assert_eq!(dropped.unwrap().dropped_entries, 60);
        assert_eq!(finalize_task.await.unwrap().unwrap().indexed_entries, 20);

        for (group, index) in [("earlier", 3), ("staged", 5)] {
            assert!(
                finalizing
                    .search(&scope, &entry_text(group, index), 10)
                    .await
                    .unwrap()
                    .is_empty(),
                "the tombstone fences the live index the finalization updated after the drop"
            );
        }
        assert!(
            finalizing
                .enumerate_scoped(&scope, enumeration(10, 0))
                .await
                .unwrap()
                .records
                .is_empty()
        );
    }

    /// A finalization is a publication attempt on a poisoned scope: while a
    /// durable row cannot be read it fails typed and the scope stays
    /// poisoned, and once the row is readable the next one serves the scope
    /// from the database again, its own stage included.
    #[tokio::test]
    async fn a_finalization_heals_a_poisoned_scope() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        store
            .index_scoped(request("survivor pending corruption", &session_id))
            .await
            .unwrap();
        corrupt_text_bytes(&db_path, &[0xff, 0x00, 0x41]);
        store.arm_hnsw_insert_failure_after(1);
        let doomed = batch(&session_id, &["doomed one", "doomed two"]);
        let err = store.index_scoped_batch(doomed).await.unwrap_err();
        assert_eq!(err.error_code(), "memory_scope_repair_failed");
        store.arm_hnsw_insert_failure_after(-1);
        let err = store.search(&scope, "survivor", 5).await.unwrap_err();
        assert_eq!(err.error_code(), "memory_scope_poisoned");

        let projection = compaction_projection(&session_id, "parent-poison", "revision-poison");
        store
            .stage_compaction_batch(
                projection.clone(),
                batch(&session_id, &["staged entry after poison"]),
            )
            .await
            .unwrap();
        let err = store
            .finalize_compaction_batch(&projection)
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "memory_text_corruption");
        let err = store.search(&scope, "survivor", 5).await.unwrap_err();
        assert_eq!(err.error_code(), "memory_scope_poisoned");

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "UPDATE memory_text SET content = ?1 WHERE point_id = \
                 (SELECT MIN(point_id) FROM memory_text)",
                params![b"survivor restored text".as_slice()],
            )
            .unwrap();
        }
        let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 1);
        for text in ["survivor restored text", "staged entry after poison"] {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
        assert_eq!(store.hnsw_point_count(), 2);
    }

    /// Insert a row the way an old binary would, with metadata that does not
    /// decode: the projection cell is NULL and nothing can say whose row it
    /// is.
    fn insert_undecodable_old_binary_row(db_path: &std::path::Path, point_id: i64, text: &str) {
        let conn = Connection::open(db_path).unwrap();
        conn.execute(
            "INSERT INTO memory_metadata (point_id, metadata_json) VALUES (?1, ?2)",
            params![point_id, b"{ not metadata".as_slice()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO memory_text (point_id, content) VALUES (?1, ?2)",
            params![point_id, text.as_bytes()],
        )
        .unwrap();
    }

    /// The rows whose projection cell is NULL: rows of an old binary that
    /// nothing has healed yet.
    fn null_projection_cells(db_path: &std::path::Path) -> i64 {
        query_i64(
            db_path,
            "SELECT COUNT(*) FROM memory_metadata WHERE session_id IS NULL",
        )
    }

    /// A row an old binary wrote into a scope this store holds loaded has a
    /// NULL projection cell, and a count of the scope's rows by that cell
    /// does not see it. A finalization that finds such a row in the store
    /// does what a finalization did before it could extend a live index: it
    /// builds its scope from the database in the call, and the build heals
    /// the cell first. The row is found after that finalization, after a
    /// second one, which finds no such row left and adds only its own entry,
    /// and after a reopen.
    #[tokio::test]
    async fn a_late_row_of_an_old_binary_is_found_after_a_finalization_on_a_loaded_scope() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let model = CountingEmbeddingModel::over(BagOfWordsEmbeddingModel::new(DEFAULT_VOCAB_DIM));
        let store = counting_store(&memory_dir, &model);
        store
            .index_scoped(request("current entry alpha bravo", &session_id))
            .await
            .unwrap();
        assert_eq!(store.hnsw_point_count(), 1, "the scope is loaded");

        insert_old_binary_row(&db_path, 100, &session_id, "legacy entry charlie delta");

        let first = compaction_projection(&session_id, "parent-legacy-a", "revision-legacy-a");
        store
            .stage_compaction_batch(
                first.clone(),
                batch(&session_id, &["staged entry echo foxtrot"]),
            )
            .await
            .unwrap();
        model.take_embedded();
        store.finalize_compaction_batch(&first).await.unwrap();
        let embedded_by_the_first = model.take_embedded();
        let texts = [
            "legacy entry charlie delta",
            "current entry alpha bravo",
            "staged entry echo foxtrot",
        ];
        for text in texts {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
        assert_eq!(
            embedded_by_the_first, 3,
            "the finalization built the scope from the database, every row of it"
        );
        assert_eq!(store.hnsw_point_count(), 3);
        assert_eq!(
            null_projection_cells(&db_path),
            0,
            "the build healed the projection cell"
        );

        let second = compaction_projection(&session_id, "parent-legacy-b", "revision-legacy-b");
        store
            .stage_compaction_batch(
                second.clone(),
                batch(&session_id, &["staged entry golf hotel"]),
            )
            .await
            .unwrap();
        model.take_embedded();
        store.finalize_compaction_batch(&second).await.unwrap();
        assert_eq!(
            model.take_embedded(),
            1,
            "no row of an old binary is left: the finalization adds its own entry"
        );
        for text in texts.into_iter().chain(["staged entry golf hotel"]) {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
        assert_eq!(store.hnsw_point_count(), 4);
        drop(store);

        let reopened = HnswMemoryStore::open(&memory_dir).unwrap();
        for text in texts.into_iter().chain(["staged entry golf hotel"]) {
            assert_eq!(nearest(&reopened, &scope, text).await, text);
        }
    }

    /// The old binary's row need not be in the finalization's scope, and the
    /// scope need not be loaded: with an unhealed row anywhere in the store
    /// a finalization takes the path it took before, whole. It builds its
    /// scope in the call, and the build heals the row on its way.
    #[tokio::test]
    async fn a_finalization_builds_its_scope_while_the_store_holds_an_unhealed_row_of_an_old_binary()
     {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let other_session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let projection =
            compaction_projection(&session_id, "parent-legacy-cold", "revision-legacy-cold");
        let model = CountingEmbeddingModel::over(BagOfWordsEmbeddingModel::new(1024));
        {
            let live = counting_store(&memory_dir, &model);
            live.index_scoped_batch(entry_batch(&session_id, "earlier", 12))
                .await
                .unwrap();
            live.stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 5))
                .await
                .unwrap();
        }

        let cold = counting_store(&memory_dir, &model);
        insert_old_binary_row(
            &db_path,
            500,
            &other_session_id,
            "legacy entry of another scope",
        );
        assert_eq!(cold.hnsw_index_count(), 0, "this store has loaded nothing");
        model.take_embedded();
        let receipt = cold.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 5);
        assert_eq!(
            model.take_embedded(),
            17,
            "the scope was built in the call, as before"
        );
        assert_eq!(cold.hnsw_point_count(), 17);
        assert_eq!(
            null_projection_cells(&db_path),
            0,
            "the build healed the other scope's row"
        );
        assert_eq!(
            nearest(&cold, &scope, &entry_text("staged", 3)).await,
            entry_text("staged", 3)
        );
    }

    /// The store holds one unhealed row of an old binary, in the finalizing
    /// scope or in another one, and the finalizing scope is loaded in this
    /// store or not. In every case the finalization takes the path it took
    /// before: it builds its scope from the database in the call, every row
    /// of it embedded, and the build heals the old binary's row. That row is
    /// found in its own scope and stays out of the other.
    async fn a_finalization_builds_its_scope_while_an_old_binary_row_is_unhealed(
        legacy_in_the_finalizing_scope: bool,
        loaded: bool,
    ) {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let other_session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let other_scope = MemorySearchScope::for_session(other_session_id.clone());
        let projection =
            compaction_projection(&session_id, "parent-earlier-path", "revision-earlier-path");
        let model = CountingEmbeddingModel::over(BagOfWordsEmbeddingModel::new(1024));
        {
            let earlier = counting_store(&memory_dir, &model);
            earlier
                .index_scoped_batch(entry_batch(&session_id, "earlier", 12))
                .await
                .unwrap();
            earlier
                .stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 5))
                .await
                .unwrap();
        }
        let store = counting_store(&memory_dir, &model);
        if loaded {
            assert_eq!(
                nearest(&store, &scope, &entry_text("earlier", 4)).await,
                entry_text("earlier", 4)
            );
        }
        assert_eq!(store.hnsw_index_count(), usize::from(loaded));

        let legacy_session_id = if legacy_in_the_finalizing_scope {
            &session_id
        } else {
            &other_session_id
        };
        insert_old_binary_row(
            &db_path,
            500,
            legacy_session_id,
            "legacy entry charlie delta",
        );

        model.take_embedded();
        let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 5);
        let scope_rows = 17 + usize::from(legacy_in_the_finalizing_scope);
        assert_eq!(
            model.take_embedded(),
            scope_rows,
            "the scope was built in the call, every row of it"
        );
        assert_eq!(store.hnsw_point_count(), scope_rows);
        assert_eq!(
            null_projection_cells(&db_path),
            0,
            "the build healed the old binary's row"
        );

        assert_eq!(
            nearest(&store, &scope, &entry_text("staged", 3)).await,
            entry_text("staged", 3)
        );
        let (home, away) = if legacy_in_the_finalizing_scope {
            (&scope, &other_scope)
        } else {
            (&other_scope, &scope)
        };
        assert_eq!(
            nearest(&store, home, "legacy entry charlie delta").await,
            "legacy entry charlie delta"
        );
        let hits = store
            .search(away, "legacy entry charlie delta", 10)
            .await
            .unwrap();
        assert!(
            hits.iter()
                .all(|hit| hit.content != "legacy entry charlie delta"),
            "the old binary's row is served in its own scope alone"
        );
    }

    #[tokio::test]
    async fn a_finalization_of_an_unloaded_scope_builds_it_while_it_holds_an_unhealed_row_of_an_old_binary()
     {
        a_finalization_builds_its_scope_while_an_old_binary_row_is_unhealed(true, false).await;
    }

    #[tokio::test]
    async fn a_finalization_on_a_loaded_scope_builds_it_while_another_scope_holds_an_unhealed_row_of_an_old_binary()
     {
        a_finalization_builds_its_scope_while_an_old_binary_row_is_unhealed(false, true).await;
    }

    /// A caller that meets a failure after a finalization keeps the stage and
    /// retries it; nothing rolls a committed batch back. The retry of a
    /// finalization that extended a loaded index changes nothing: one stage
    /// row, no row written, no point ID taken, no text embedded, no point
    /// added, and the reporting form answers no record.
    #[tokio::test]
    async fn a_finalization_repeated_after_it_extended_a_loaded_index_changes_nothing() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let model = CountingEmbeddingModel::over(BagOfWordsEmbeddingModel::new(1024));
        let store = counting_store(&memory_dir, &model);
        store
            .index_scoped_batch(entry_batch(&session_id, "earlier", 40))
            .await
            .unwrap();
        let projection = compaction_projection(&session_id, "parent-retry", "revision-retry");
        store
            .stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 20))
            .await
            .unwrap();
        model.take_embedded();
        let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 20);
        assert_eq!(
            model.take_embedded(),
            20,
            "the finalization extended the loaded index"
        );
        assert_eq!(store.hnsw_point_count(), 60);
        let rows = query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata");
        let issued = query_i64(
            &db_path,
            "SELECT high_water FROM memory_allocator WHERE id = 0",
        );

        let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 20);
        assert!(
            store
                .finalize_compaction_batch_reporting(&projection)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(model.take_embedded(), 0, "the retries embedded nothing");
        assert_eq!(store.hnsw_point_count(), 60);
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_compaction_stage"),
            1,
            "one stage row"
        );
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata"),
            rows,
            "the retries wrote no row"
        );
        assert_eq!(
            query_i64(
                &db_path,
                "SELECT high_water FROM memory_allocator WHERE id = 0",
            ),
            issued,
            "and took no point ID"
        );
        for (group, index) in [("earlier", 7), ("staged", 0), ("staged", 19)] {
            assert_eq!(
                nearest(&store, &scope, &entry_text(group, index)).await,
                entry_text(group, index)
            );
        }
    }

    /// A row of an old binary whose metadata does not decode belongs to no
    /// scope anyone can name: it is the store's typed fault, met by every
    /// build of a scope. A finalization meets it where it did before, in the
    /// build that follows its commit: when the fault is answered the stage is
    /// finalized, its row is in the memory tables, and the scope is poisoned.
    /// Once the row decodes, a retry of the same finalization writes nothing
    /// more and takes no point ID, and the scope is served, every row found.
    async fn an_undecodable_row_of_an_old_binary_fails_a_finalization_after_its_commit(
        loaded: bool,
    ) {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let projection =
            compaction_projection(&session_id, "parent-undecodable", "revision-undecodable");
        {
            let earlier = HnswMemoryStore::open(&memory_dir).unwrap();
            earlier
                .index_scoped(request("current entry alpha bravo", &session_id))
                .await
                .unwrap();
            earlier
                .stage_compaction_batch(
                    projection.clone(),
                    batch(&session_id, &["staged entry echo foxtrot"]),
                )
                .await
                .unwrap();
        }
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        if loaded {
            assert_eq!(
                nearest(&store, &scope, "current entry alpha bravo").await,
                "current entry alpha bravo"
            );
        }
        assert_eq!(store.hnsw_index_count(), usize::from(loaded));

        insert_undecodable_old_binary_row(&db_path, 100, "legacy entry charlie delta");

        let err = store
            .finalize_compaction_batch(&projection)
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "memory_embedding");
        assert_eq!(
            query_i64(
                &db_path,
                "SELECT COUNT(*) FROM memory_compaction_stage WHERE state = 'finalized'",
            ),
            1,
            "the stage was finalized before the fault was met"
        );
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata"),
            3,
            "and its row is in the memory tables"
        );
        let issued = query_i64(
            &db_path,
            "SELECT high_water FROM memory_allocator WHERE id = 0",
        );
        let err = store.search(&scope, "current", 5).await.unwrap_err();
        assert_eq!(err.error_code(), "memory_scope_poisoned");

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "UPDATE memory_metadata SET metadata_json = ?1 WHERE point_id = 100",
                params![serde_json::to_vec(&meta(&session_id)).unwrap()],
            )
            .unwrap();
        }
        let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 1);
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_compaction_stage"),
            1,
            "one stage row"
        );
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata"),
            3,
            "the retry wrote no row"
        );
        assert_eq!(
            query_i64(
                &db_path,
                "SELECT high_water FROM memory_allocator WHERE id = 0",
            ),
            issued,
            "and took no point ID"
        );
        for text in [
            "legacy entry charlie delta",
            "current entry alpha bravo",
            "staged entry echo foxtrot",
        ] {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
    }

    #[tokio::test]
    async fn an_undecodable_row_of_an_old_binary_fails_a_finalization_on_a_loaded_scope_after_its_commit()
     {
        an_undecodable_row_of_an_old_binary_fails_a_finalization_after_its_commit(true).await;
    }

    #[tokio::test]
    async fn an_undecodable_row_of_an_old_binary_fails_a_finalization_on_an_unloaded_scope_after_its_commit()
     {
        an_undecodable_row_of_an_old_binary_fails_a_finalization_after_its_commit(false).await;
    }

    /// A batch indexed directly into a loaded scope, in a store that holds an
    /// unhealed row of an old binary, does what such a batch did before: it
    /// adds its point to the live index it finds, builds nothing and heals
    /// nothing. The old binary's row stays out of the index until the scope
    /// is next built.
    #[tokio::test]
    async fn a_batch_adds_to_a_loaded_scope_while_the_store_holds_an_unhealed_row_of_an_old_binary()
    {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped(request("current entry alpha bravo", &session_id))
            .await
            .unwrap();
        insert_old_binary_row(&db_path, 100, &session_id, "legacy entry charlie delta");

        store
            .index_scoped(request("fresh entry india juliet", &session_id))
            .await
            .unwrap();
        assert_eq!(
            store.hnsw_point_count(),
            2,
            "the batch added its point and built nothing"
        );
        assert_eq!(null_projection_cells(&db_path), 1, "and healed nothing");
        for text in ["current entry alpha bravo", "fresh entry india juliet"] {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
        let hits = store
            .search(&scope, "legacy entry charlie delta", 10)
            .await
            .unwrap();
        assert!(
            hits.iter()
                .all(|hit| hit.content != "legacy entry charlie delta"),
            "the old binary's row waits for the scope's next build"
        );
        drop(store);

        let reopened = HnswMemoryStore::open(&memory_dir).unwrap();
        for text in [
            "legacy entry charlie delta",
            "current entry alpha bravo",
            "fresh entry india juliet",
        ] {
            assert_eq!(nearest(&reopened, &scope, text).await, text);
        }
    }

    /// The same where the batch finds its live index behind the scope's rows
    /// and the old binary's row does not decode. Before, a batch into a
    /// loaded scope judged nothing and built nothing, so it met no fault of
    /// another row. It still succeeds, and its point joins the index it
    /// found.
    #[tokio::test]
    async fn a_batch_into_a_loaded_scope_does_not_meet_the_fault_of_an_undecodable_old_binary_row()
    {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped(request("current entry alpha bravo", &session_id))
            .await
            .unwrap();
        let other = HnswMemoryStore::open(&memory_dir).unwrap();
        other
            .index_scoped(request("foreign entry kilo lima", &session_id))
            .await
            .unwrap();
        insert_undecodable_old_binary_row(&db_path, 100, "legacy entry charlie delta");

        let receipt = store
            .index_scoped(request("fresh entry india juliet", &session_id))
            .await
            .unwrap();
        assert_eq!(receipt.indexed_entries, 1);
        assert_eq!(
            store.hnsw_point_count(),
            2,
            "its point joined the index it found"
        );
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata"),
            4,
            "the batch's row is durable"
        );
        for text in ["current entry alpha bravo", "fresh entry india juliet"] {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
    }

    /// Remove one row of a scope from both tables, as the rollback of the
    /// batch that wrote it does.
    fn remove_row(db_path: &std::path::Path, point_id: i64) {
        let conn = Connection::open(db_path).unwrap();
        conn.execute(
            "DELETE FROM memory_metadata WHERE point_id = ?1",
            params![point_id],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM memory_text WHERE point_id = ?1",
            params![point_id],
        )
        .unwrap();
    }

    fn highest_point_id(db_path: &std::path::Path) -> i64 {
        query_i64(db_path, "SELECT MAX(point_id) FROM memory_metadata")
    }

    /// A batch that judged nothing leaves an index nothing has judged. Here
    /// the index holds a row that left and lacks one another store added
    /// when such a batch extends it, and another read then heals the old
    /// binary's row. The next finalization finds no such row, judges the
    /// index, and does not take it as current: it builds the scope, the row
    /// that left is not served and the other store's row is found.
    #[tokio::test]
    async fn an_index_a_batch_extended_without_judging_it_is_built_at_the_next_judgment() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let other_session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped_batch(batch(
                &session_id,
                &["kept entry alpha", "leaving entry bravo"],
            ))
            .await
            .unwrap();
        remove_row(&db_path, 1);
        let other = HnswMemoryStore::open(&memory_dir).unwrap();
        other
            .index_scoped(request("newcomer entry charlie", &session_id))
            .await
            .unwrap();
        insert_old_binary_row(
            &db_path,
            100,
            &other_session_id,
            "legacy entry of another scope",
        );

        store
            .index_scoped(request("fresh entry delta", &session_id))
            .await
            .unwrap();

        // An enumeration of the old binary's scope heals its row.
        let enumerated = store
            .enumerate_scoped(
                &MemorySearchScope::for_session(other_session_id),
                enumeration(10, 0),
            )
            .await
            .unwrap();
        assert_eq!(enumerated.records.len(), 1);
        assert_eq!(null_projection_cells(&db_path), 0);

        let projection = compaction_projection(&session_id, "parent-unjudged", "revision-unjudged");
        store
            .stage_compaction_batch(
                projection.clone(),
                batch(&session_id, &["staged entry echo"]),
            )
            .await
            .unwrap();
        store.finalize_compaction_batch(&projection).await.unwrap();
        for text in [
            "kept entry alpha",
            "newcomer entry charlie",
            "fresh entry delta",
            "staged entry echo",
        ] {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
        let hits = store
            .search(&scope, "leaving entry bravo", 10)
            .await
            .unwrap();
        assert!(
            hits.iter().all(|hit| hit.content != "leaving entry bravo"),
            "the row that left its scope is not served"
        );
        assert_eq!(store.hnsw_point_count(), 4);
    }

    /// An embedding model of three dimensions that knows five texts, so that
    /// a search for one of them has a known nearest point and score. Any
    /// other text has no direction and matches nothing.
    struct FiveTextEmbeddingModel;

    impl EmbeddingModel for FiveTextEmbeddingModel {
        fn dimension(&self) -> usize {
            3
        }

        fn embed(&self, text: &str) -> Vec<f32> {
            match text {
                "old alpha" => vec![1.0, 0.0, 0.0],
                "near replacement" => vec![0.0, 0.8, 0.6],
                "third" => vec![-1.0, 0.0, 0.0],
                "replacement" => vec![0.0, 1.0, 0.0],
                "new stage" => vec![0.0, 0.0, 1.0],
                _ => vec![0.0, 0.0, 0.0],
            }
        }
    }

    fn five_text_store(memory_dir: &std::path::Path) -> HnswMemoryStore {
        HnswMemoryStore::open_with_policy(
            memory_dir,
            MemoryRankingPolicy::new(Arc::new(FiveTextEmbeddingModel), HnswParams::default()),
        )
        .unwrap()
    }

    /// The nearest entry to `query` and its score.
    async fn top(store: &HnswMemoryStore, scope: &MemorySearchScope, query: &str) -> (String, f32) {
        store
            .search(scope, query, 1)
            .await
            .unwrap()
            .into_iter()
            .next()
            .map(|hit| (hit.content, hit.score))
            .unwrap()
    }

    /// A scope a store holds loaded, three rows. Its lowest row then leaves
    /// without the scope's tombstone, and an old binary issues that row's ID
    /// again for a row of other text, with a NULL projection cell. Once that
    /// cell is healed the scope has as many rows as the live index holds and
    /// the same highest ID: the index holds a point for a row that is gone,
    /// under the ID of one it has never seen.
    struct ReplacedRow {
        _dir: TempDir,
        memory_dir: std::path::PathBuf,
        db_path: std::path::PathBuf,
        session_id: SessionId,
        scope: MemorySearchScope,
        store: HnswMemoryStore,
        rows: i64,
        highest: i64,
    }

    async fn a_loaded_scope_whose_lowest_row_an_old_binary_replaced() -> ReplacedRow {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = five_text_store(&memory_dir);
        for text in ["old alpha", "near replacement", "third"] {
            store
                .index_scoped(request(text, &session_id))
                .await
                .unwrap();
        }
        assert_eq!(store.hnsw_point_count(), 3, "the scope is loaded");
        let rows = query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata");
        let highest = highest_point_id(&db_path);
        let old_id = query_i64(
            &db_path,
            "SELECT point_id FROM memory_text WHERE content = CAST('old alpha' AS BLOB)",
        );
        assert!(old_id < highest);

        remove_row(&db_path, old_id);
        insert_old_binary_row(&db_path, old_id, &session_id, "replacement");
        assert_eq!(null_projection_cells(&db_path), 1);
        ReplacedRow {
            _dir: dir,
            memory_dir,
            db_path,
            session_id,
            scope,
            store,
            rows,
            highest,
        }
    }

    impl ReplacedRow {
        /// The scope's next finalization by the store that holds it loaded,
        /// then what that store answers for the replacement's text, beside
        /// what a store opened afresh on the same files answers.
        async fn answers_after_the_next_finalization(&self) -> ((String, f32), (String, f32)) {
            let projection =
                compaction_projection(&self.session_id, "parent-replaced", "revision-replaced");
            self.store
                .stage_compaction_batch(projection.clone(), batch(&self.session_id, &["new stage"]))
                .await
                .unwrap();
            self.store
                .finalize_compaction_batch(&projection)
                .await
                .unwrap();
            let afresh = five_text_store(&self.memory_dir);
            (
                top(&self.store, &self.scope, "replacement").await,
                top(&afresh, &self.scope, "replacement").await,
            )
        }

        /// The scope has as many rows, and the same highest ID, as when the
        /// store's live index was built.
        fn assert_the_scope_counts_as_before(&self) {
            assert_eq!(null_projection_cells(&self.db_path), 0);
            assert_eq!(
                query_i64(&self.db_path, "SELECT COUNT(*) FROM memory_metadata"),
                self.rows
            );
            assert_eq!(highest_point_id(&self.db_path), self.highest);
        }
    }

    /// The answer of a store whose index holds the replacement under its own
    /// text: the replacement itself, at no distance.
    fn assert_the_replacement_is_the_nearest(answer: &(String, f32)) {
        assert_eq!(answer.0, "replacement");
        assert!((answer.1 - 1.0).abs() < 1e-6, "{answer:?}");
    }

    /// The old binary's row is healed by an enumeration of the store that
    /// holds the scope loaded, not by a publisher. The scope then counts as
    /// it did when the live index was built, and no row of an old binary is
    /// left for the next finalization to find. That finalization still does
    /// not take the index as current: a heal by this process has passed
    /// since the index was built, so it builds the scope, and the store
    /// answers as one opened afresh does.
    #[tokio::test]
    async fn a_replaced_row_healed_by_an_enumeration_is_found_after_the_next_finalization() {
        let replaced = a_loaded_scope_whose_lowest_row_an_old_binary_replaced().await;
        let page = replaced
            .store
            .enumerate_scoped(&replaced.scope, enumeration(10, 0))
            .await
            .unwrap();
        assert!(
            page.records
                .iter()
                .any(|record| record.content == "replacement")
        );
        replaced.assert_the_scope_counts_as_before();

        let (held, afresh) = replaced.answers_after_the_next_finalization().await;
        assert_the_replacement_is_the_nearest(&afresh);
        assert_eq!(held, afresh);
    }

    /// The same where another store of this process, on the same files,
    /// heals the row: the heals of a process are known to every store it has
    /// open on those files.
    #[tokio::test]
    async fn a_replaced_row_healed_by_another_store_of_this_process_is_found_after_the_next_finalization()
     {
        let replaced = a_loaded_scope_whose_lowest_row_an_old_binary_replaced().await;
        let other = five_text_store(&replaced.memory_dir);
        let page = other
            .enumerate_scoped(&replaced.scope, enumeration(10, 0))
            .await
            .unwrap();
        assert!(
            page.records
                .iter()
                .any(|record| record.content == "replacement")
        );
        replaced.assert_the_scope_counts_as_before();

        let (held, afresh) = replaced.answers_after_the_next_finalization().await;
        assert_the_replacement_is_the_nearest(&afresh);
        assert_eq!(held, afresh);
    }

    /// A heal that fails part way has healed the rows before the one it
    /// failed on, and they stay healed. Here it heals the replaced row and
    /// then meets a row that does not decode: the enumeration answers the
    /// store's typed fault. With that row alone removed, the next
    /// finalization still builds the scope, as after a heal that succeeded.
    #[tokio::test]
    async fn a_replaced_row_healed_by_a_heal_that_then_failed_is_found_after_the_next_finalization()
    {
        let replaced = a_loaded_scope_whose_lowest_row_an_old_binary_replaced().await;
        insert_undecodable_old_binary_row(&replaced.db_path, 1000, "legacy entry charlie delta");
        let err = replaced
            .store
            .enumerate_scoped(&replaced.scope, enumeration(10, 0))
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "memory_embedding");
        assert_eq!(
            null_projection_cells(&replaced.db_path),
            1,
            "the replaced row is healed; the row that does not decode is not"
        );
        remove_row(&replaced.db_path, 1000);
        replaced.assert_the_scope_counts_as_before();

        let (held, afresh) = replaced.answers_after_the_next_finalization().await;
        assert_the_replacement_is_the_nearest(&afresh);
        assert_eq!(held, afresh);
    }

    /// The documented limit of the judgment, as the code stands: a row that
    /// ANOTHER PROCESS healed. This process learns of no heal, the scope
    /// counts as it did when the live index was built, and the next
    /// finalization extends the index. A search reuses that index and
    /// nothing marks it: the store answers the replacement's text with its
    /// old neighbour, search after search, until the scope is next built.
    /// The other process is made here by the heal's own statement on a
    /// connection of its own.
    ///
    /// The row states what happens, not what should: it changes when a heal
    /// leaves a durable trace that every process reads.
    #[tokio::test]
    async fn the_limit_a_replaced_row_healed_by_another_process_gives_stale_results_until_the_scope_is_built()
     {
        let replaced = a_loaded_scope_whose_lowest_row_an_old_binary_replaced().await;
        {
            let conn = Connection::open(&replaced.db_path).unwrap();
            conn.execute(
                "UPDATE memory_metadata SET session_id = ?1 WHERE session_id IS NULL",
                params![replaced.session_id.to_string()],
            )
            .unwrap();
        }
        replaced.assert_the_scope_counts_as_before();

        let (held, afresh) = replaced.answers_after_the_next_finalization().await;
        assert_the_replacement_is_the_nearest(&afresh);
        assert_eq!(held.0, "near replacement", "the stale result");
        assert!((held.1 - 0.9).abs() < 1e-4, "{held:?}");
        assert_eq!(
            top(&replaced.store, &replaced.scope, "replacement").await,
            held,
            "and again: a search consumes nothing"
        );
    }

    /// An index is judged by the heals that had passed when its rows were
    /// read, not when it was published. Here a finalization builds its scope
    /// (the store holds an unhealed row of an old binary, of another scope)
    /// and is held between its build and the publication of the index. In
    /// that time the scope's lowest row is replaced by an old binary, and
    /// another store of this process heals the replacement as it opens. The
    /// published index holds the rows as they were read, and the next
    /// finalization does not take it as current: it builds the scope, and
    /// the store answers as one opened afresh does.
    #[tokio::test]
    async fn a_heal_between_a_build_and_its_publication_leaves_the_index_to_be_built_again() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let other_session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = Arc::new(five_text_store(&memory_dir));
        for text in ["old alpha", "near replacement", "third"] {
            store
                .index_scoped(request(text, &session_id))
                .await
                .unwrap();
        }
        let old_id = query_i64(
            &db_path,
            "SELECT point_id FROM memory_text WHERE content = CAST('old alpha' AS BLOB)",
        );
        insert_old_binary_row(&db_path, 500, &other_session_id, "elsewhere");

        let first = compaction_projection(&session_id, "parent-held", "revision-held");
        store
            .stage_compaction_batch(first.clone(), batch(&session_id, &["new stage"]))
            .await
            .unwrap();
        let pause = store.arm_finalize_publish_pause();
        let finalizing = Arc::clone(&store);
        let finalize_task =
            tokio::spawn(async move { finalizing.finalize_compaction_batch(&first).await });
        wait_for_pause(&pause).await;

        // The scope is built and not yet published. Judged after the held
        // finalization is released, so a failed step cannot leave it held.
        remove_row(&db_path, old_id);
        insert_old_binary_row(&db_path, old_id, &session_id, "replacement");
        let other = HnswMemoryStore::open_with_policy(
            &memory_dir,
            MemoryRankingPolicy::new(Arc::new(FiveTextEmbeddingModel), HnswParams::default()),
        );
        let unhealed = null_projection_cells(&db_path);
        release_pause(&pause).await;
        other.unwrap();
        assert_eq!(unhealed, 0, "the other store healed the replacement");
        assert_eq!(finalize_task.await.unwrap().unwrap().indexed_entries, 1);
        assert_eq!(
            store.hnsw_point_count(),
            4,
            "the index was published as it was built"
        );

        let second = compaction_projection(&session_id, "parent-after", "revision-after");
        store
            .stage_compaction_batch(second.clone(), batch(&session_id, &["later stage"]))
            .await
            .unwrap();
        store.finalize_compaction_batch(&second).await.unwrap();
        let afresh = five_text_store(&memory_dir);
        let (held, afresh) = (
            top(&store, &scope, "replacement").await,
            top(&afresh, &scope, "replacement").await,
        );
        assert_the_replacement_is_the_nearest(&afresh);
        assert_eq!(held, afresh);
    }

    /// A point ID is issued once. The rollback of a batch that committed
    /// removes its rows and leaves the allocator's counter where it stood,
    /// and so does the removal of the highest row: the next row takes an ID
    /// above every ID ever issued, in the same process and after a reopen.
    /// The judgment of a live index by its rows' count and highest ID rests
    /// on this.
    #[tokio::test]
    async fn a_point_id_is_not_issued_again_after_its_row_left() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped_batch(batch(&session_id, &["kept zero", "kept one"]))
            .await
            .unwrap();
        assert_eq!(highest_point_id(&db_path), 1);

        // A batch whose rows committed (IDs 2 and 3) and were rolled back.
        store.arm_hnsw_insert_failure_after(0);
        store
            .index_scoped_batch(batch(
                &session_id,
                &["rolled back two", "rolled back three"],
            ))
            .await
            .unwrap_err();
        store.arm_hnsw_insert_failure_after(-1);
        assert_eq!(highest_point_id(&db_path), 1, "the batch's rows are gone");

        store
            .index_scoped(request("after the rollback", &session_id))
            .await
            .unwrap();
        assert_eq!(
            highest_point_id(&db_path),
            4,
            "the rolled back IDs 2 and 3 are not issued again"
        );

        // The highest row leaves; the store is reopened.
        remove_row(&db_path, 4);
        drop(store);
        let reopened = HnswMemoryStore::open(&memory_dir).unwrap();
        reopened
            .index_scoped(request("after the reopen", &session_id))
            .await
            .unwrap();
        assert_eq!(
            highest_point_id(&db_path),
            5,
            "ID 4 is not issued again after its row left and the store was reopened"
        );
    }

    /// A live index that holds a row which has since left its scope, while
    /// another writer added one: the scope has as many rows as the index
    /// holds, and a different highest ID, because the newcomer's ID is above
    /// every ID ever issued. The next finalization by the store that holds
    /// the index does not extend it: it builds the scope from the database.
    /// The row that left is not served, and the newcomer is found.
    #[tokio::test]
    async fn a_finalization_does_not_extend_an_index_that_holds_a_row_that_left() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped_batch(batch(
                &session_id,
                &["kept entry alpha", "leaving entry bravo"],
            ))
            .await
            .unwrap();
        assert_eq!(store.hnsw_point_count(), 2);

        remove_row(&db_path, 1);
        let other = HnswMemoryStore::open(&memory_dir).unwrap();
        other
            .index_scoped(request("newcomer entry charlie", &session_id))
            .await
            .unwrap();
        assert_eq!(highest_point_id(&db_path), 2);
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata"),
            2,
            "as many rows as the first store's index holds"
        );

        let projection = compaction_projection(&session_id, "parent-left", "revision-left");
        store
            .stage_compaction_batch(
                projection.clone(),
                batch(&session_id, &["staged entry delta"]),
            )
            .await
            .unwrap();
        store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(
            store.hnsw_point_count(),
            3,
            "the finalization built the scope from the database"
        );

        for text in [
            "kept entry alpha",
            "newcomer entry charlie",
            "staged entry delta",
        ] {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
        let hits = store
            .search(&scope, "leaving entry bravo", 10)
            .await
            .unwrap();
        assert!(
            hits.iter().all(|hit| hit.content != "leaving entry bravo"),
            "the row that left its scope is not served"
        );
    }

    /// The same for a batch indexed directly: it builds the index again.
    #[tokio::test]
    async fn a_batch_does_not_extend_an_index_that_holds_a_row_that_left() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped_batch(batch(
                &session_id,
                &["kept entry alpha", "leaving entry bravo"],
            ))
            .await
            .unwrap();

        remove_row(&db_path, 1);
        let other = HnswMemoryStore::open(&memory_dir).unwrap();
        other
            .index_scoped(request("newcomer entry charlie", &session_id))
            .await
            .unwrap();

        store
            .index_scoped(request("fresh entry delta", &session_id))
            .await
            .unwrap();
        assert_eq!(store.hnsw_point_count(), 3);
        for text in [
            "kept entry alpha",
            "newcomer entry charlie",
            "fresh entry delta",
        ] {
            assert_eq!(nearest(&store, &scope, text).await, text);
        }
        let hits = store
            .search(&scope, "leaving entry bravo", 10)
            .await
            .unwrap();
        assert!(hits.iter().all(|hit| hit.content != "leaving entry bravo"));
    }

    /// The store a host opens to settle a session that no live agent holds
    /// has loaded nothing. Its reporting finalization answers the stage's
    /// records and does no index work: no text is embedded and no scope is
    /// loaded, whatever the scope already holds.
    #[tokio::test]
    async fn a_finalization_by_a_store_that_never_loaded_the_scope_embeds_nothing() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let projection = compaction_projection(&session_id, "parent-cold", "revision-cold");
        let model = CountingEmbeddingModel::over(BagOfWordsEmbeddingModel::new(1024));
        {
            let live = counting_store(&memory_dir, &model);
            live.index_scoped_batch(entry_batch(&session_id, "earlier", 60))
                .await
                .unwrap();
            live.stage_compaction_batch(projection.clone(), entry_batch(&session_id, "staged", 9))
                .await
                .unwrap();
        }

        let cold = counting_store(&memory_dir, &model);
        model.take_embedded();
        let published = cold
            .finalize_compaction_batch_reporting(&projection)
            .await
            .unwrap();
        assert_eq!(
            published
                .iter()
                .map(|record| record.content.clone())
                .collect::<Vec<_>>(),
            (0..9)
                .map(|index| entry_text("staged", index))
                .collect::<Vec<_>>()
        );
        assert_eq!(model.take_embedded(), 0);
        assert_eq!(cold.hnsw_index_count(), 0);
        assert!(
            cold.finalize_compaction_batch_reporting(&projection)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(model.take_embedded(), 0);
        assert_eq!(cold.hnsw_index_count(), 0);
    }

    /// A finalization that extends a loaded index, or finds its scope not
    /// loaded, reads none of the scope's earlier rows, so it does not meet a
    /// text row that was corrupted after the scope was loaded: it publishes
    /// its stage and the loaded index gains it. The corruption is reported,
    /// typed, by the reads that meet the row: a search whose candidates
    /// include it, and the scope's next build.
    #[tokio::test]
    async fn a_text_row_corrupted_after_its_scope_was_loaded_fails_the_reads_that_meet_it() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        store
            .index_scoped(request("current entry alpha bravo", &session_id))
            .await
            .unwrap();
        assert_eq!(store.hnsw_point_count(), 1, "the scope is loaded");
        corrupt_text_bytes(&db_path, &[0xff, 0x00, 0x41]);

        let projection = compaction_projection(&session_id, "parent-corrupt", "revision-corrupt");
        store
            .stage_compaction_batch(
                projection.clone(),
                batch(&session_id, &["staged entry echo foxtrot"]),
            )
            .await
            .unwrap();
        let receipt = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(receipt.indexed_entries, 1);
        assert_eq!(
            store.hnsw_point_count(),
            2,
            "the loaded index gained the stage's entry"
        );

        // One candidate, the stage's entry: the corrupt row is not read.
        assert_eq!(
            nearest(&store, &scope, "staged entry echo foxtrot").await,
            "staged entry echo foxtrot"
        );
        // Both rows are candidates: the corrupt one fails the search.
        let err = store
            .search(&scope, "staged entry echo foxtrot", 5)
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "memory_text_corruption");

        let reopened = HnswMemoryStore::open(&memory_dir).unwrap();
        let err = reopened
            .search(&scope, "staged entry echo foxtrot", 1)
            .await
            .unwrap_err();
        assert_eq!(
            err.error_code(),
            "memory_text_corruption",
            "the scope's next build reads every row"
        );
    }

    #[tokio::test]
    async fn test_hnsw_index_and_search() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let other_session_id = SessionId::new();

        store
            .index_scoped(request(
                "The user wants to implement a REST API with authentication",
                &session_id,
            ))
            .await
            .unwrap();
        store
            .index_scoped(request(
                "Configuration files use TOML format for settings",
                &session_id,
            ))
            .await
            .unwrap();
        store
            .index_scoped(request(
                "JWT tokens handle authentication and authorization",
                &other_session_id,
            ))
            .await
            .unwrap();

        let results = store
            .search(&scope, "REST API authentication", 10)
            .await
            .unwrap();
        assert!(!results.is_empty());
        assert!(
            results
                .iter()
                .all(|result| scope.includes(&result.metadata))
        );
        assert!(
            results[0].content.contains("REST") || results[0].content.contains("authentication"),
            "Top result should be relevant: {}",
            results[0].content
        );
    }

    #[tokio::test]
    async fn test_hnsw_search_empty_store() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let scope = MemorySearchScope::for_session(SessionId::new());

        let results = store.search(&scope, "anything", 10).await.unwrap();
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn test_hnsw_search_limit() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        for i in 0..10 {
            store
                .index_scoped(request(
                    format!("Item {i} with keyword test data"),
                    &session_id,
                ))
                .await
                .unwrap();
        }

        let results = store.search(&scope, "test", 3).await.unwrap();
        assert!(results.len() <= 3);
    }

    #[tokio::test]
    async fn test_hnsw_search_scopes_before_candidate_selection() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        for _ in 0..32 {
            let other_session_id = SessionId::new();
            store
                .index_scoped(request(
                    "needle recall exact global candidate",
                    &other_session_id,
                ))
                .await
                .unwrap();
        }
        store
            .index_scoped(request("needle recall scoped survivor", &session_id))
            .await
            .unwrap();

        let results = store
            .search(&scope, "needle recall exact global candidate", 1)
            .await
            .unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].metadata.session_id, session_id);
        assert!(
            results[0].content.contains("scoped survivor"),
            "scoped candidates must be ranked before the limit is applied"
        );
    }

    /// Gate (#240): a partial in-memory HNSW failure mid-batch must not leave
    /// phantom neighbor slots. The DB rows for the failed batch are rolled back,
    /// so the live scoped index is repaired (rebuilt from surviving DB rows) and
    /// a subsequent search in the same live process selects no DB-deleted point.
    #[tokio::test]
    async fn test_partial_hnsw_failure_repairs_live_index_no_phantom_neighbors() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        // A clean committed entry that must remain the only live candidate.
        store
            .index_scoped(request("alpha survivor entry one", &session_id))
            .await
            .unwrap();
        assert_eq!(store.hnsw_point_count(), 1);

        // Arm a partial mid-batch failure: the first insert of the next batch
        // lands in the live HNSW, the rest fail, and the whole batch's DB rows
        // are rolled back. Without repair, the live index would retain a slot
        // for the now-DB-deleted first point.
        store.arm_hnsw_insert_failure_after(1);
        let batch = MemoryIndexBatch::new(
            MemoryIndexScope::for_session(session_id.clone()),
            vec![
                request("beta doomed entry two", &session_id),
                request("gamma doomed entry three", &session_id),
                request("delta doomed entry four", &session_id),
            ],
        )
        .unwrap();
        let err = store.index_scoped_batch(batch).await.unwrap_err();
        assert_eq!(err.error_code(), "memory_lock_poisoned");

        // Disarm injection for subsequent searches.
        store.arm_hnsw_insert_failure_after(-1);

        // The live index now matches the DB exactly: only the one survivor.
        assert_eq!(
            store.hnsw_point_count(),
            1,
            "repaired live index must contain exactly the surviving DB rows"
        );

        // Search against the text of a DB-deleted (doomed) entry. The repaired
        // index must not surface a phantom neighbor slot for the rolled-back
        // point; only DB-present content can be returned.
        let results = store
            .search(&scope, "beta doomed entry two", 10)
            .await
            .unwrap();
        for result in &results {
            assert!(
                result.content.contains("survivor"),
                "search must only return DB-present content, got: {}",
                result.content
            );
        }
        assert!(
            results.iter().all(|r| scope.includes(&r.metadata)),
            "all results stay within the requested scope"
        );

        // The survivor is still discoverable by its own text.
        let survivor = store
            .search(&scope, "alpha survivor entry one", 1)
            .await
            .unwrap();
        assert_eq!(survivor.len(), 1);
        assert!(survivor[0].content.contains("survivor"));
    }

    #[tokio::test]
    async fn test_hnsw_many_small_scopes_use_bounded_index_hints_across_reopen() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let mut session_ids = Vec::new();

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            for i in 0..48 {
                let session_id = SessionId::new();
                store
                    .index_scoped(request(
                        format!("single scoped memory entry {i}"),
                        &session_id,
                    ))
                    .await
                    .unwrap();
                session_ids.push(session_id);
            }

            assert_eq!(
                store.hnsw_index_count(),
                session_ids.len(),
                "one-entry scopes keep separate scoped indexes for recall"
            );
            assert!(
                store
                    .hnsw_index_hints()
                    .iter()
                    .all(|hint| *hint == MIN_INDEX_ELEMENTS_HINT),
                "many one-entry scopes must not allocate oversized HNSW indexes"
            );
            assert_eq!(store.hnsw_point_count(), session_ids.len());
        }

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            assert_eq!(
                store.hnsw_index_count(),
                0,
                "open is lazy: no scoped indexes are built until first use"
            );

            let last_session = session_ids.last().unwrap();
            let results = store
                .search(
                    &MemorySearchScope::for_session(last_session.clone()),
                    "single scoped memory entry 47",
                    1,
                )
                .await
                .unwrap();
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].metadata.session_id, *last_session);

            assert_eq!(
                store.hnsw_index_count(),
                1,
                "only the searched scope is loaded"
            );
            assert!(
                store
                    .hnsw_index_hints()
                    .iter()
                    .all(|hint| *hint == MIN_INDEX_ELEMENTS_HINT),
                "lazily loaded one-entry scoped indexes keep bounded hints"
            );
            assert_eq!(store.hnsw_point_count(), 1);
        }
    }

    #[tokio::test]
    async fn test_hnsw_persists_across_reopen() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            store
                .index_scoped(request(
                    "Persistent memory entry about Rust programming",
                    &session_id,
                ))
                .await
                .unwrap();
        }

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            let results = store.search(&scope, "Rust programming", 5).await.unwrap();
            assert!(!results.is_empty(), "Data should survive reopen");
            assert!(results[0].content.contains("Rust"));
        }
    }

    #[tokio::test]
    async fn test_hnsw_score_range() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        store
            .index_scoped(request("Exact match query text here", &session_id))
            .await
            .unwrap();

        let results = store
            .search(&scope, "Exact match query text here", 1)
            .await
            .unwrap();
        assert!(!results.is_empty());
        assert!(
            results[0].score > 0.9,
            "Exact match should have high score, got: {}",
            results[0].score
        );
        assert!(results[0].score <= 1.0);
        assert!(results[0].score >= 0.0);
    }

    /// Embedding model that maps every input to a single fixed bucket, so all
    /// content collapses to one ranking vector regardless of text.
    struct ConstantEmbeddingModel {
        dim: usize,
    }

    impl EmbeddingModel for ConstantEmbeddingModel {
        fn dimension(&self) -> usize {
            self.dim
        }

        fn embed(&self, _text: &str) -> Vec<f32> {
            let mut v = vec![0.0f32; self.dim];
            v[0] = 1.0;
            v
        }
    }

    #[tokio::test]
    async fn test_injected_policy_is_ranking_authority() {
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        // Default policy: distinct text embeds distinctly, so an unrelated query
        // does not perfectly match indexed content.
        let default_score = {
            let dir = TempDir::new().unwrap();
            let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
            store
                .index_scoped(request("alpha beta gamma", &session_id))
                .await
                .unwrap();
            let results = store
                .search(&scope, "completely unrelated query", 1)
                .await
                .unwrap();
            results.first().map(|r| r.score)
        };

        // Injected constant policy: every text collapses to the same vector, so
        // the unrelated query matches the indexed content with score ~1.0.
        let constant_score = {
            let dir = TempDir::new().unwrap();
            let policy = MemoryRankingPolicy::new(
                Arc::new(ConstantEmbeddingModel { dim: 16 }),
                HnswParams::default(),
            );
            let store =
                HnswMemoryStore::open_with_policy(dir.path().join("memory"), policy).unwrap();
            store
                .index_scoped(request("alpha beta gamma", &session_id))
                .await
                .unwrap();
            let results = store
                .search(&scope, "completely unrelated query", 1)
                .await
                .unwrap();
            results.first().map(|r| r.score)
        };

        // The injected policy is the authority: ranking output differs from the
        // default hard-coded scheme.
        let constant_score = constant_score.expect("constant policy matches all content");
        assert!(
            constant_score > 0.99,
            "constant embedding policy must rank unrelated text as a match, got {constant_score}"
        );
        assert!(
            default_score.map(|s| s < 0.99).unwrap_or(true),
            "default policy must not rank unrelated text as a perfect match"
        );
    }

    /// Overwrite a point's durable text bytes with invalid UTF-8, out-of-band.
    fn corrupt_text_bytes(db_path: &std::path::Path, bytes: &[u8]) {
        let conn = Connection::open(db_path).unwrap();
        let updated = conn
            .execute("UPDATE memory_text SET content = ?1", params![bytes])
            .unwrap();
        assert!(updated > 0, "corruption fixture must hit at least one row");
    }

    /// Gate: corrupt durable text bytes are a typed store-corruption fault on
    /// the first lazy scope load after reopen, never lossy-decoded into
    /// searchable content. (Open itself is migration + heal only and does not
    /// touch text rows.)
    #[tokio::test]
    async fn test_corrupt_text_bytes_fail_closed_on_first_scope_load() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            store
                .index_scoped(request("clean entry before corruption", &session_id))
                .await
                .unwrap();
        }
        corrupt_text_bytes(&memory_dir.join("memory.sqlite3"), &[0xff, 0xfe, 0x41]);

        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        let scope = MemorySearchScope::for_session(session_id);
        let err = store
            .search(&scope, "clean entry before corruption", 5)
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "memory_text_corruption");
    }

    /// Gate: corrupt durable text bytes surface as the typed fault on the
    /// search rehydration path instead of returning mojibake content.
    #[tokio::test]
    async fn test_corrupt_text_bytes_fail_closed_on_search() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        store
            .index_scoped(request("entry destined for corruption", &session_id))
            .await
            .unwrap();
        corrupt_text_bytes(&memory_dir.join("memory.sqlite3"), &[0xc3, 0x28]);

        let err = store
            .search(&scope, "entry destined for corruption", 5)
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "memory_text_corruption");
    }

    /// Gate: a live neighbor slot whose durable row is gone is typed
    /// index/store divergence, not a silently skipped candidate.
    #[tokio::test]
    async fn test_missing_durable_row_is_typed_divergence_not_skip() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        store
            .index_scoped(request("row deleted out of band", &session_id))
            .await
            .unwrap();
        {
            let conn = Connection::open(memory_dir.join("memory.sqlite3")).unwrap();
            conn.execute("DELETE FROM memory_text", []).unwrap();
        }

        let err = store
            .search(&scope, "row deleted out of band", 5)
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "memory_index_divergence");
    }

    /// Gate: when the post-rollback repair rebuild itself fails, the scope is
    /// poisoned (search fails closed with the typed fault, never phantom
    /// neighbors), and the next successful index attempt self-heals the scope
    /// by rebuilding it from durable rows.
    #[tokio::test]
    async fn test_repair_failure_poisons_scope_then_next_index_self_heals() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        // A committed survivor whose text we corrupt so the repair rebuild
        // fails with a typed fault.
        store
            .index_scoped(request("survivor pending corruption", &session_id))
            .await
            .unwrap();
        corrupt_text_bytes(&db_path, &[0xff, 0x00, 0x41]);

        // Partial mid-batch in-memory failure: rollback succeeds, but the
        // repair rebuild hits the corrupt survivor and fails.
        store.arm_hnsw_insert_failure_after(1);
        let batch = MemoryIndexBatch::new(
            MemoryIndexScope::for_session(session_id.clone()),
            vec![
                request("doomed one", &session_id),
                request("doomed two", &session_id),
            ],
        )
        .unwrap();
        let err = store.index_scoped_batch(batch).await.unwrap_err();
        assert_eq!(err.error_code(), "memory_scope_repair_failed");
        store.arm_hnsw_insert_failure_after(-1);

        // The poisoned scope fails reads closed.
        let err = store.search(&scope, "survivor", 5).await.unwrap_err();
        assert_eq!(err.error_code(), "memory_scope_poisoned");

        // Restore valid durable bytes, then index again: the scope self-heals
        // by rebuilding from durable rows (survivor + the new entry).
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "UPDATE memory_text SET content = ?1",
                params![b"survivor restored text".as_slice()],
            )
            .unwrap();
        }
        store
            .index_scoped(request("fresh entry after heal", &session_id))
            .await
            .unwrap();

        let results = store
            .search(&scope, "fresh entry after heal", 5)
            .await
            .unwrap();
        assert!(
            results
                .iter()
                .any(|r| r.content.contains("fresh entry after heal")),
            "self-healed scope must serve durable-derived candidates"
        );
        let survivor = store
            .search(&scope, "survivor restored text", 5)
            .await
            .unwrap();
        assert!(
            survivor
                .iter()
                .any(|r| r.content.contains("survivor restored text")),
            "self-healed scope must include pre-existing durable rows"
        );
    }

    #[tokio::test]
    async fn test_distinct_failures_surface_as_distinct_typed_variants() {
        // Embedding/metadata serialization failures vs storage faults are
        // distinguishable typed variants, not a single stringly arm.
        assert_eq!(
            MemoryStoreError::Embedding("x".into()).error_code(),
            "memory_embedding"
        );
        assert_eq!(
            MemoryStoreError::Storage("x".into()).error_code(),
            "memory_storage"
        );
        assert_eq!(
            MemoryStoreError::LockPoisoned.error_code(),
            "memory_lock_poisoned"
        );
        assert_eq!(
            MemoryStoreError::PointIdOverflow.error_code(),
            "memory_point_id_overflow"
        );
        assert_eq!(
            MemoryStoreError::PointIdOutOfRange.error_code(),
            "memory_point_id_out_of_range"
        );
        assert_eq!(
            MemoryStoreError::TextCorruption { point_id: 7 }.error_code(),
            "memory_text_corruption"
        );
        assert_eq!(
            MemoryStoreError::IndexDivergence { point_id: 7 }.error_code(),
            "memory_index_divergence"
        );
        assert_eq!(
            MemoryStoreError::ScopePoisoned.error_code(),
            "memory_scope_poisoned"
        );
        assert_eq!(
            MemoryStoreError::ScopeRepairFailed {
                original: Box::new(MemoryStoreError::LockPoisoned),
                repair: Box::new(MemoryStoreError::TextCorruption { point_id: 7 }),
            }
            .error_code(),
            "memory_scope_repair_failed"
        );
    }

    /// The supported floor is released schema v2. An unledgered v1 shape is
    /// refused without being inferred, migrated, or stamped.
    #[tokio::test]
    async fn test_unledgered_pre_session_id_schema_is_refused_unmutated() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        std::fs::create_dir_all(&memory_dir).unwrap();
        let db_path = memory_dir.join("memory.sqlite3");
        let session_a = SessionId::new();
        let session_b = SessionId::new();
        create_pre_migration_db(
            &db_path,
            &[
                (0, &session_a, "alpha entry from the old world"),
                (1, &session_a, "beta entry from the old world"),
                (2, &session_b, "gamma entry in another scope"),
            ],
        );

        let result = HnswMemoryStore::open(&memory_dir);
        assert!(
            result.is_err(),
            "unledgered owned memory schema must be refused"
        );
        let err = result.err().unwrap();
        assert!(
            err.to_string().contains("no ledger row"),
            "unexpected refusal: {err}"
        );
        assert_eq!(
            query_i64(&db_path, "SELECT MAX(point_id) FROM memory_metadata"),
            2,
            "refusal mutated legacy rows"
        );
        let conn = Connection::open(&db_path).unwrap();
        let projected_columns: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('memory_metadata')
                 WHERE name = 'session_id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(projected_columns, 0, "refusal altered legacy schema");
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, MEMORY_DOMAIN.name).unwrap(),
            None
        );
    }

    /// Gate: the migration is idempotent across reopens — no duplicate
    /// columns, allocator preserved, store fully functional.
    #[tokio::test]
    async fn test_migration_is_idempotent_across_reopens() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            store
                .index_scoped(request("entry surviving reopens", &session_id))
                .await
                .unwrap();
        }
        {
            let _store = HnswMemoryStore::open(&memory_dir).unwrap();
        }
        let store = HnswMemoryStore::open(&memory_dir).unwrap();

        let db_path = memory_dir.join("memory.sqlite3");
        let conn = Connection::open(&db_path).unwrap();
        let session_id_columns: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('memory_metadata') WHERE name = 'session_id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            session_id_columns, 1,
            "repeated opens must not re-add the column"
        );
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_allocator"),
            1,
            "allocator stays a single row"
        );

        let scope = MemorySearchScope::for_session(session_id);
        let results = store
            .search(&scope, "entry surviving reopens", 5)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
    }

    /// Gate: a row written by an old binary after migration (column-list
    /// INSERT, NULL projection cell) is healed by the lazy scope load and is
    /// fully searchable — never permanently invisible.
    #[tokio::test]
    async fn test_null_session_id_row_healed_by_lazy_search_load() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let store = HnswMemoryStore::open(&memory_dir).unwrap();

        insert_old_binary_row(&db_path, 100, &session_id, "row from an old binary");

        let scope = MemorySearchScope::for_session(session_id.clone());
        let results = store
            .search(&scope, "row from an old binary", 5)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].metadata.session_id, session_id);
        assert_eq!(
            query_i64(
                &db_path,
                "SELECT COUNT(*) FROM memory_metadata WHERE session_id IS NULL",
            ),
            0,
            "the lazy load healed the projection cell"
        );
    }

    /// Gate: enumerate and drop heal NULL projection cells before their
    /// scoped SQL, so old-binary rows are enumerated and dropped, never
    /// silently skipped.
    #[tokio::test]
    async fn test_null_session_id_row_healed_before_enumerate_and_drop() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let store = HnswMemoryStore::open(&memory_dir).unwrap();

        insert_old_binary_row(&db_path, 100, &session_id, "old binary row to enumerate");

        let scope = MemorySearchScope::for_session(session_id.clone());
        let page = store
            .enumerate_scoped(&scope, enumeration(10, 0))
            .await
            .unwrap();
        assert_eq!(page.records.len(), 1);
        assert!(page.records[0].content.contains("old binary row"));

        // A fresh old-binary row is also visible to drop's heal.
        insert_old_binary_row(&db_path, 101, &session_id, "second old binary row");
        let receipt = store
            .drop_scope(&MemoryOwner::canonical_session(session_id.clone()))
            .await
            .unwrap();
        assert_eq!(receipt.dropped_entries, 2);
        assert_eq!(receipt.owner.session_id(), &session_id);
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata"),
            0
        );
        assert_eq!(query_i64(&db_path, "SELECT COUNT(*) FROM memory_text"), 0);
    }

    /// Gate: an old-binary row whose point_id ran past the allocator's
    /// high-water mark must not wedge inserts on a permanent primary-key
    /// collision — allocation self-heals past MAX(point_id).
    #[tokio::test]
    async fn test_old_binary_row_does_not_wedge_point_allocation() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let store = HnswMemoryStore::open(&memory_dir).unwrap();

        // high_water is 0; the old-binary row lands far past it.
        insert_old_binary_row(&db_path, 100, &session_id, "old binary high row");

        store
            .index_scoped(request("new binary row after the gap", &session_id))
            .await
            .unwrap();
        assert_eq!(
            query_i64(&db_path, "SELECT MAX(point_id) FROM memory_metadata"),
            101,
            "allocation must jump past the old-binary row"
        );
        assert_eq!(
            query_i64(
                &db_path,
                "SELECT high_water FROM memory_allocator WHERE id = 0"
            ),
            102
        );
    }

    /// Danger-line regression: indexing into an existing-but-unloaded scope
    /// after a fresh open must build the live index from durable rows first —
    /// an empty live index would silently hide the scope's prior entries.
    #[tokio::test]
    async fn test_index_into_unloaded_existing_scope_serves_prior_entries() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            store
                .index_scoped(request("prior alpha entry", &session_id))
                .await
                .unwrap();
        }

        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        assert_eq!(store.hnsw_index_count(), 0, "open must not load scopes");
        // Index into the unloaded scope WITHOUT searching first.
        store
            .index_scoped(request("fresh beta entry", &session_id))
            .await
            .unwrap();

        let prior = store.search(&scope, "prior alpha entry", 5).await.unwrap();
        assert!(
            prior
                .iter()
                .any(|r| r.content.contains("prior alpha entry")),
            "prior durable entries must stay searchable after an insert into an unloaded scope"
        );
        let fresh = store.search(&scope, "fresh beta entry", 5).await.unwrap();
        assert!(fresh.iter().any(|r| r.content.contains("fresh beta entry")));
        assert_eq!(store.hnsw_point_count(), 2);
    }

    /// Gate: drop_scope removes the scope's rows durably (both tables, one
    /// transaction), reports the metadata-row count, and leaves other scopes
    /// untouched.
    #[tokio::test]
    async fn test_drop_scope_removes_rows_durably_and_preserves_other_scopes() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_a = SessionId::new();
        let session_b = SessionId::new();
        let scope_a = MemorySearchScope::for_session(session_a.clone());
        let scope_b = MemorySearchScope::for_session(session_b.clone());

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            store
                .index_scoped(request("doomed alpha entry", &session_a))
                .await
                .unwrap();
            store
                .index_scoped(request("doomed beta entry", &session_a))
                .await
                .unwrap();
            store
                .index_scoped(request("surviving gamma entry", &session_b))
                .await
                .unwrap();

            let receipt = store
                .drop_scope(&MemoryOwner::canonical_session(session_a.clone()))
                .await
                .unwrap();
            assert_eq!(receipt.dropped_entries, 2);
            assert_eq!(receipt.owner.session_id(), &session_a);

            let dropped = store
                .search(&scope_a, "doomed alpha entry", 10)
                .await
                .unwrap();
            assert!(dropped.is_empty(), "dropped scope must serve nothing");
            let page = store
                .enumerate_scoped(&scope_a, enumeration(10, 0))
                .await
                .unwrap();
            assert!(page.records.is_empty());
            assert_eq!(page.next_offset, None);

            let surviving = store
                .search(&scope_b, "surviving gamma entry", 10)
                .await
                .unwrap();
            assert_eq!(surviving.len(), 1);
        }

        // Durability: rows are gone across reopen, the other scope's remain.
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata"),
            1
        );
        assert_eq!(query_i64(&db_path, "SELECT COUNT(*) FROM memory_text"), 1);
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        assert!(
            store
                .search(&scope_a, "doomed alpha entry", 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .search(&scope_b, "surviving gamma entry", 10)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    /// Dropping a scope with no durable rows is a successful no-op receipt.
    #[tokio::test]
    async fn test_drop_scope_unknown_scope_reports_zero() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let receipt = store
            .drop_scope(&MemoryOwner::canonical_session(SessionId::new()))
            .await
            .unwrap();
        assert_eq!(receipt.dropped_entries, 0);
    }

    /// Gate: point IDs are never reused after drop_scope — the durable
    /// allocator's high-water mark survives the deletion.
    #[tokio::test]
    async fn test_point_ids_never_reused_after_drop_scope() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let store = HnswMemoryStore::open(&memory_dir).unwrap();

        store
            .index_scoped(request("first doomed entry", &session_id))
            .await
            .unwrap();
        store
            .index_scoped(request("second doomed entry", &session_id))
            .await
            .unwrap();
        assert_eq!(
            query_i64(&db_path, "SELECT MAX(point_id) FROM memory_metadata"),
            1
        );

        store
            .drop_scope(&MemoryOwner::canonical_session(session_id.clone()))
            .await
            .unwrap();

        let replacement_session_id = SessionId::new();
        store
            .index_scoped(request("entry after the drop", &replacement_session_id))
            .await
            .unwrap();
        assert_eq!(
            query_i64(&db_path, "SELECT MAX(point_id) FROM memory_metadata"),
            2,
            "IDs must strictly increase across a drop, never recycle"
        );
        assert_eq!(
            query_i64(
                &db_path,
                "SELECT high_water FROM memory_allocator WHERE id = 0"
            ),
            3
        );
    }

    /// Gate: enumeration pages raw scope rows deterministically in
    /// durable-id (insertion) order, scoped to the requested owner.
    #[tokio::test]
    async fn test_enumerate_scoped_pages_deterministically_in_insertion_order() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let other_session = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        let texts = [
            "entry number zero",
            "entry number one",
            "entry number two",
            "entry number three",
            "entry number four",
        ];
        for (i, text) in texts.iter().enumerate() {
            store
                .index_scoped(request(*text, &session_id))
                .await
                .unwrap();
            // Interleave another scope's rows: they must not perturb this
            // scope's raw-offset accounting.
            store
                .index_scoped(request(format!("interloper {i}"), &other_session))
                .await
                .unwrap();
        }

        let first = store
            .enumerate_scoped(&scope, enumeration(2, 0))
            .await
            .unwrap();
        assert_eq!(first.records.len(), 2);
        assert_eq!(first.records[0].content, "entry number zero");
        assert_eq!(first.records[1].content, "entry number one");
        assert_eq!(first.next_offset, Some(2));

        let second = store
            .enumerate_scoped(&scope, enumeration(2, 2))
            .await
            .unwrap();
        assert_eq!(second.records.len(), 2);
        assert_eq!(second.records[0].content, "entry number two");
        assert_eq!(second.records[1].content, "entry number three");
        assert_eq!(second.next_offset, Some(4));

        let last = store
            .enumerate_scoped(&scope, enumeration(2, 4))
            .await
            .unwrap();
        assert_eq!(last.records.len(), 1);
        assert_eq!(last.records[0].content, "entry number four");
        assert_eq!(last.next_offset, None);

        // Determinism: an identical request returns the identical page.
        let replay = store
            .enumerate_scoped(&scope, enumeration(2, 0))
            .await
            .unwrap();
        assert_eq!(replay.records.len(), 2);
        assert_eq!(replay.records[0].content, "entry number zero");
        assert_eq!(replay.records[1].content, "entry number one");
        assert_eq!(replay.next_offset, Some(2));
    }

    /// Gate: `source_overlap` filters on typed metadata after the raw-row
    /// page is selected — a page may return fewer than `limit` records while
    /// `next_offset` still advances by raw rows scanned.
    #[tokio::test]
    async fn test_enumerate_scoped_source_overlap_filters_post_deserialize() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let indexed_at = UNIX_EPOCH + Duration::from_secs(1_000);

        store
            .index_scoped(request_with(
                "covers zero to five",
                &session_id,
                MessageRange::new(0, 5).unwrap(),
                indexed_at,
            ))
            .await
            .unwrap();
        store
            .index_scoped(request_with(
                "covers five to ten",
                &session_id,
                MessageRange::new(5, 10).unwrap(),
                indexed_at,
            ))
            .await
            .unwrap();
        store
            .index_scoped(request_with(
                "covers ten to fifteen",
                &session_id,
                MessageRange::new(10, 15).unwrap(),
                indexed_at,
            ))
            .await
            .unwrap();

        let page = store
            .enumerate_scoped(
                &scope,
                MemoryEnumerationRequest {
                    limit: 10,
                    offset: 0,
                    source_overlap: Some(MessageRange::new(4, 6).unwrap()),
                    indexed_after: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(page.records.len(), 2);
        assert_eq!(page.records[0].content, "covers zero to five");
        assert_eq!(page.records[1].content, "covers five to ten");
        assert_eq!(page.next_offset, None);

        // Fewer than limit: only the first raw row survives the filter, but
        // all three raw rows were scanned.
        let narrow = store
            .enumerate_scoped(
                &scope,
                MemoryEnumerationRequest {
                    limit: 10,
                    offset: 0,
                    source_overlap: Some(MessageRange::new(0, 1).unwrap()),
                    indexed_after: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(narrow.records.len(), 1);
        assert_eq!(narrow.records[0].content, "covers zero to five");
        assert_eq!(narrow.next_offset, None);
    }

    /// Gate: `indexed_after` admits strictly-later records only,
    /// disambiguating compaction generations whose source offsets restart.
    #[tokio::test]
    async fn test_enumerate_scoped_indexed_after_filter() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let generation_one = UNIX_EPOCH + Duration::from_secs(1_000);
        let generation_two = UNIX_EPOCH + Duration::from_secs(2_000);

        store
            .index_scoped(request_with(
                "first generation summary",
                &session_id,
                MessageRange::new(0, 3).unwrap(),
                generation_one,
            ))
            .await
            .unwrap();
        store
            .index_scoped(request_with(
                "second generation summary",
                &session_id,
                MessageRange::new(0, 3).unwrap(),
                generation_two,
            ))
            .await
            .unwrap();

        let page = store
            .enumerate_scoped(
                &scope,
                MemoryEnumerationRequest {
                    limit: 10,
                    offset: 0,
                    source_overlap: None,
                    indexed_after: Some(generation_one),
                },
            )
            .await
            .unwrap();
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].content, "second generation summary");

        // Strictly after: the boundary instant itself is excluded.
        let none_left = store
            .enumerate_scoped(
                &scope,
                MemoryEnumerationRequest {
                    limit: 10,
                    offset: 0,
                    source_overlap: None,
                    indexed_after: Some(generation_two),
                },
            )
            .await
            .unwrap();
        assert!(none_left.records.is_empty());
    }

    /// Gate: enumeration propagates typed corruption instead of skipping the
    /// undecodable row.
    #[tokio::test]
    async fn test_enumerate_scoped_corruption_fails_closed() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        store
            .index_scoped(request("entry destined for corruption", &session_id))
            .await
            .unwrap();
        corrupt_text_bytes(&memory_dir.join("memory.sqlite3"), &[0xc3, 0x28]);

        let err = store
            .enumerate_scoped(&scope, enumeration(10, 0))
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "memory_text_corruption");
    }

    /// Gate: a metadata row whose text row is gone is typed index/store
    /// divergence on enumeration, not a silently skipped record.
    #[tokio::test]
    async fn test_enumerate_scoped_missing_text_row_is_typed_divergence() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        store
            .index_scoped(request("row deleted out of band", &session_id))
            .await
            .unwrap();
        {
            let conn = Connection::open(memory_dir.join("memory.sqlite3")).unwrap();
            conn.execute("DELETE FROM memory_text", []).unwrap();
        }

        let err = store
            .enumerate_scoped(&scope, enumeration(10, 0))
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "memory_index_divergence");
    }

    /// Enumerating an empty or unknown scope yields an empty terminal page.
    #[tokio::test]
    async fn test_enumerate_scoped_empty_scope() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let scope = MemorySearchScope::for_session(SessionId::new());

        let page = store
            .enumerate_scoped(&scope, enumeration(10, 0))
            .await
            .unwrap();
        assert!(page.records.is_empty());
        assert_eq!(page.next_offset, None);
    }

    /// A zero-limit request scans nothing but still reports whether raw scope
    /// rows remain past the offset.
    #[tokio::test]
    async fn test_enumerate_scoped_limit_zero_is_typed_error() {
        // A zero limit cannot advance the raw-row cursor (`next_offset` would
        // equal the request offset), so a standard follow-`next_offset`
        // pagination loop would never terminate. Reject it fail-closed.
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        store
            .index_scoped(request("entry".to_string(), &session_id))
            .await
            .unwrap();

        let error = store
            .enumerate_scoped(&scope, enumeration(0, 1))
            .await
            .expect_err("limit zero must be rejected");
        assert!(matches!(error, MemoryStoreError::EnumerationLimitZero));
        assert_eq!(error.error_code(), "memory_enumeration_limit_zero");
    }

    fn batch(session_id: &SessionId, contents: &[&str]) -> MemoryIndexBatch {
        MemoryIndexBatch::new(
            MemoryIndexScope::for_session(session_id.clone()),
            contents
                .iter()
                .map(|content| request(*content, session_id))
                .collect(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn empty_text_is_never_indexed_and_never_outranks_a_real_match() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());

        // A producer can still build `Indexable("")` directly; the store's
        // seam must skip it on both the live and the staged path.
        let receipt = store
            .index_scoped_batch(batch(
                &session_id,
                &["", "the quick brown fox", "  \n\t ", ""],
            ))
            .await
            .unwrap();
        assert_eq!(receipt.indexed_entries, 1);
        let staged = store
            .stage_compaction_batch(
                compaction_projection(&session_id, "parent-empty", "revision-empty"),
                batch(&session_id, &["", "   ", "staged lazy dog"]),
            )
            .await
            .unwrap();
        assert_eq!(staged.staged_entries, 1);

        let results = store.search(&scope, "fox", 10).await.unwrap();
        assert_eq!(results.len(), 1, "only the real entry is indexed");
        assert_eq!(results[0].content, "the quick brown fox");
        assert_eq!(
            query_i64(
                &dir.path().join("memory").join("memory.sqlite3"),
                "SELECT COUNT(*) FROM memory_text",
            ),
            1
        );
    }

    #[tokio::test]
    async fn empty_query_returns_no_hits() {
        let dir = TempDir::new().unwrap();
        let store = HnswMemoryStore::open(dir.path().join("memory")).unwrap();
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        store
            .index_scoped_batch(batch(&session_id, &["something real to find"]))
            .await
            .unwrap();

        for query in ["", "   ", "\n\t"] {
            assert!(
                store.search(&scope, query, 10).await.unwrap().is_empty(),
                "query {query:?} has no direction and must match nothing"
            );
        }
        assert_eq!(store.search(&scope, "real", 10).await.unwrap().len(), 1);
    }

    /// Bag-of-words embeddings, except that the text "opaque" embeds to the
    /// zero vector, as an injected model might for text it cannot represent.
    struct ZeroForOpaqueModel {
        inner: BagOfWordsEmbeddingModel,
    }

    impl EmbeddingModel for ZeroForOpaqueModel {
        fn dimension(&self) -> usize {
            self.inner.dimension()
        }

        fn embed(&self, text: &str) -> Vec<f32> {
            if text == "opaque" {
                vec![0.0; self.inner.dimension()]
            } else {
                self.inner.embed(text)
            }
        }
    }

    #[tokio::test]
    async fn zero_norm_embeddings_never_occupy_a_neighbor_slot() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let policy = || {
            MemoryRankingPolicy::new(
                Arc::new(ZeroForOpaqueModel {
                    inner: BagOfWordsEmbeddingModel::new(DEFAULT_VOCAB_DIM),
                }),
                HnswParams::default(),
            )
        };
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        {
            let store = HnswMemoryStore::open_with_policy(&memory_dir, policy()).unwrap();
            store
                .index_scoped_batch(batch(
                    &session_id,
                    &["opaque", "apple pie recipe", "opaque"],
                ))
                .await
                .unwrap();
            let live = store.search(&scope, "apple", 10).await.unwrap();
            assert_eq!(live.len(), 1, "zero-norm points stay out of the live index");
            assert_eq!(live[0].content, "apple pie recipe");
        }
        // The lazy rebuild from durable rows applies the same rule.
        let store = HnswMemoryStore::open_with_policy(&memory_dir, policy()).unwrap();
        let rebuilt = store.search(&scope, "apple", 10).await.unwrap();
        assert_eq!(rebuilt.len(), 1);
        assert_eq!(rebuilt[0].content, "apple pie recipe");
        assert_eq!(store.hnsw_point_count(), 1);
    }

    #[tokio::test]
    async fn released_v2_store_with_empty_rows_is_purged_on_open() {
        let dir = TempDir::new().unwrap();
        let memory_dir = dir.path().join("memory");
        let db_path = memory_dir.join("memory.sqlite3");
        let session_id = SessionId::new();
        let scope = MemorySearchScope::for_session(session_id.clone());
        let projection = compaction_projection(&session_id, "parent-v2", "revision-v2");

        {
            let store = HnswMemoryStore::open(&memory_dir).unwrap();
            store
                .index_scoped_batch(batch(
                    &session_id,
                    &["deploy the release on friday", "the cat sat on the mat"],
                ))
                .await
                .unwrap();
        }

        // Shape the file as 0.8.50 left it: ledger version 2, empty rows
        // written by compaction, and a staged batch carrying an empty entry
        // whose digest and count include it.
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "UPDATE meerkat_schema SET version = 2 WHERE domain = 'memory'",
                [],
            )
            .unwrap();
            for (offset, text) in ["", "", "   ", "\n", ""].iter().enumerate() {
                let point_id = 1_000 + i64::try_from(offset).unwrap();
                let meta_json = serde_json::to_vec(&meta(&session_id)).unwrap();
                conn.execute(
                    "INSERT INTO memory_metadata (point_id, metadata_json, session_id) \
                     VALUES (?1, ?2, ?3)",
                    params![point_id, meta_json, session_id.to_string()],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO memory_text (point_id, content) VALUES (?1, ?2)",
                    params![point_id, text.as_bytes()],
                )
                .unwrap();
            }
            let staged_entries = vec![
                DurableCompactionStageEntry {
                    content: String::new(),
                    metadata: meta(&session_id),
                },
                DurableCompactionStageEntry {
                    content: "staged real memory".to_string(),
                    metadata: meta(&session_id),
                },
            ];
            conn.execute(
                "INSERT INTO memory_compaction_stage \
                 (session_id, parent_revision, revision, commit_fingerprint, entries_json, \
                  payload_digest, indexed_entries, state) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 2, 'staged')",
                params![
                    projection.session_id().to_string(),
                    projection.parent_revision(),
                    projection.revision(),
                    projection.commit_fingerprint(),
                    serde_json::to_vec(&staged_entries).unwrap(),
                    compaction_stage_payload_digest(&staged_entries).unwrap(),
                ],
            )
            .unwrap();
        }

        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        assert_eq!(
            query_i64(
                &db_path,
                "SELECT version FROM meerkat_schema WHERE domain = 'memory'"
            ),
            3
        );
        assert_eq!(query_i64(&db_path, "SELECT COUNT(*) FROM memory_text"), 2);
        assert_eq!(
            query_i64(&db_path, "SELECT COUNT(*) FROM memory_metadata"),
            2
        );
        assert_eq!(
            query_i64(
                &db_path,
                "SELECT indexed_entries FROM memory_compaction_stage WHERE state = 'staged'"
            ),
            1
        );

        let results = store.search(&scope, "release friday", 10).await.unwrap();
        assert!(!results.is_empty());
        assert_eq!(results[0].content, "deploy the release on friday");
        assert!(
            results
                .iter()
                .all(|result| !result.content.trim().is_empty())
        );

        // A retried stage of the same rewrite still compares equal to the
        // rewritten stage, and finalizing publishes only the real entry.
        let retried = store
            .stage_compaction_batch(
                projection.clone(),
                batch(&session_id, &["", "staged real memory"]),
            )
            .await
            .unwrap();
        assert_eq!(retried.staged_entries, 1);
        let finalized = store.finalize_compaction_batch(&projection).await.unwrap();
        assert_eq!(finalized.indexed_entries, 1);
        let staged_hits = store.search(&scope, "staged real memory", 1).await.unwrap();
        assert_eq!(staged_hits[0].content, "staged real memory");
        drop(store);

        // Idempotent: a later open finds nothing more to purge.
        let store = HnswMemoryStore::open(&memory_dir).unwrap();
        assert_eq!(query_i64(&db_path, "SELECT COUNT(*) FROM memory_text"), 3);
        // Approximate search recall is not an exact oracle, even for three
        // points: check the rebuilt index cardinality and the exact durable
        // texts instead. The search loads the scoped index.
        let _ = store.search(&scope, "cat mat", 10).await.unwrap();
        assert_eq!(store.hnsw_point_count(), 3);
        let mut texts = store
            .enumerate_scoped(&scope, enumeration(10, 0))
            .await
            .unwrap()
            .records
            .into_iter()
            .map(|record| record.content)
            .collect::<Vec<_>>();
        texts.sort();
        assert_eq!(
            texts,
            [
                "deploy the release on friday",
                "staged real memory",
                "the cat sat on the mat",
            ]
        );
    }
}
