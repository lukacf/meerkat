//! SQLite-backed session store.

use crate::error::into_session_store_error;
use crate::json_column::JsonColumnBytes;
use crate::{SessionFilter, SessionStore, SessionStoreError, StoreError};
use async_trait::async_trait;
use meerkat_core::session_store::{
    HeadCanonicalAuthorityCrossing, HeadCanonicalStoreActivation, IncrementalSessionStore,
    PreparedHeadCanonicalMutation, PreparedHeadCanonicalParentSplice,
    PreparedHeadCanonicalParentTransition, PreparedHeadCanonicalRewriteMutation,
    RetainedStrandLayout, SESSION_ROW_LINEAGE_REBASE_INTERVAL, SaveGuardWitness, SessionHead,
    SessionHeadCas, SessionMessageRowPrefixAccumulator, SessionRowLineageAnchor, StrandLayout,
    StrandRewriteLayout, StrandSegment, StrandSplice, TranscriptStrandId,
    VerifiedHeadCanonicalTranscriptHistory, head_canonical_plain_save_guard_with_prefix_witness,
    reconstruct_rewrite_record, session_head_cas_token, strand_layout_for_history,
    strand_layout_for_retained_history, validate_save_head_transition,
};
use meerkat_core::time_compat::SystemTime;
use meerkat_core::transcript_messages_digest;
use meerkat_core::types::Message;
use meerkat_core::{
    ComponentEventPrefixAuthority, PreparedComponentEventSuffix, Released0810ImportEvidence,
    RetiredTranscriptGraphBase, SerializedComponentEvent, Session, SessionHeadMetadataCell,
    SessionHeadMetadataCellIdentity, SessionHeadMetadataIdentity, SessionHeadMetadataProjection,
    SessionHeadMetadataValueDigest, SessionId, SessionMeta, StoredComponentEventRow,
    TranscriptGraphPrefixAccumulator, TranscriptRevisionBody, TranscriptRevisionEdge,
    TranscriptRewriteCommit, TranscriptRewritePrefixAccumulator, TranscriptRewriteRecord,
    ValidatedTranscriptHistory, VerifiedComponentEventSequence,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use uuid::Uuid;

/// Per-store SQLite contention policy. The default tolerates the long WAL
/// writer holds produced by large durable snapshot commits while keeping the
/// wait bounded. Runtime/session stores may override it per instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteConnectionOptions {
    /// Maximum time SQLite's busy handler waits and retries a locked write.
    pub busy_timeout: Duration,
}

impl Default for SqliteConnectionOptions {
    fn default() -> Self {
        Self {
            busy_timeout: meerkat_sqlite::SHARED_BUSY_TIMEOUT,
        }
    }
}

const CREATE_SESSIONS_TABLE_SQL: &str = r"
CREATE TABLE IF NOT EXISTS sessions (
    session_id TEXT PRIMARY KEY,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    message_count INTEGER NOT NULL,
    total_tokens INTEGER NOT NULL,
    metadata_json TEXT NOT NULL,
    session_json BLOB NOT NULL
)";

const CREATE_SESSIONS_UPDATED_INDEX_SQL: &str = r"
CREATE INDEX IF NOT EXISTS sessions_updated_idx
ON sessions(updated_at_ms DESC, session_id ASC)";

// Incremental session persistence (a downstream ask).
//
// Canonical-representation rule (per session): a `session_heads` row exists
// => the head representation is canonical and the blob row (if any) is a
// frozen migration archive, never read or written again; no head row => the
// legacy blob behavior stays byte-for-byte unchanged.
//
// Row-materialization rule (per session): a linked strand owns only its exact
// splice span plus any direct append tail beyond the link's immutable logical
// endpoint. Every other row resolves through the named successor. Current
// prepared rewrites therefore store the child delta over its parent; released
// 0.8.10 strands may retain the inverse parent-to-child supersession shape
// until their one-time verified activation. Both directions obey the same
// mechanical overlay invariant and avoid a fresh full transcript per rewrite
// (measured pre-fix: 98 rewrites of a 371-message transcript => 16,672 rows /
// 24 MB for one session).
const CREATE_SESSION_STRAND_MESSAGES_TABLE_SQL: &str = r"
CREATE TABLE IF NOT EXISTS session_strand_messages (
    session_id TEXT NOT NULL,
    strand TEXT NOT NULL,
    seq INTEGER NOT NULL,
    message_json BLOB NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, strand, seq)
)";

// Strand overlay edges: `strand` owns exactly `[splice_start, splice_end)` and
// resolves its shared prefix/suffix through `successor`. A strand with no link
// owns every logical row directly.
const CREATE_SESSION_STRAND_LINKS_TABLE_SQL: &str = r"
CREATE TABLE IF NOT EXISTS session_strand_links (
    session_id TEXT NOT NULL,
    strand TEXT NOT NULL,
    successor TEXT NOT NULL,
    strand_len INTEGER NOT NULL,
    splice_start INTEGER NOT NULL,
    splice_end INTEGER NOT NULL,
    successor_end INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, strand)
)";

const CREATE_SESSION_REWRITES_TABLE_SQL: &str = r"
CREATE TABLE IF NOT EXISTS session_rewrites (
    session_id TEXT NOT NULL,
    rewrite_idx INTEGER NOT NULL,
    parent_strand TEXT NOT NULL,
    parent_len INTEGER NOT NULL,
    strand TEXT NOT NULL,
    strand_len INTEGER NOT NULL,
    commit_json BLOB NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, rewrite_idx)
)";

const CREATE_SESSION_HEADS_TABLE_SQL: &str = r"
CREATE TABLE IF NOT EXISTS session_heads (
    session_id TEXT PRIMARY KEY,
    version INTEGER NOT NULL,
    strand TEXT NOT NULL,
    head_revision TEXT NOT NULL,
    message_count INTEGER NOT NULL,
    rewrite_count INTEGER NOT NULL,
    total_tokens INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    metadata_json TEXT NOT NULL,
    head_json BLOB NOT NULL,
    cas_token TEXT NOT NULL
)";

// One row per session whose transcript graph a head-canonical store has
// re-anchored: the retired prefix (every retired commit plus the rewrite- and
// graph-prefix accumulators at the cut) and the anchor the retained
// `session_rewrites` rows chain from. Rows below `retired_count` are deleted
// in the same transaction that writes this row.
const CREATE_SESSION_TRANSCRIPT_RETIREMENTS_TABLE_SQL: &str = r"
CREATE TABLE session_transcript_retirements (
    session_id TEXT PRIMARY KEY,
    retired_count INTEGER NOT NULL,
    base_json BLOB NOT NULL,
    created_at_ms INTEGER NOT NULL
)";

const CREATE_SESSION_HEADS_UPDATED_INDEX_SQL: &str = r"
CREATE INDEX IF NOT EXISTS session_heads_updated_idx
ON session_heads(updated_at_ms DESC, session_id ASC)";

const ADD_SESSION_REWRITES_GRAPH_EDGE_COLUMN_SQL: &str =
    "ALTER TABLE session_rewrites ADD COLUMN graph_edge_json BLOB";

const CREATE_SESSION_COMPONENT_EVENTS_TABLE_SQL: &str = r"
CREATE TABLE session_component_events (
    session_id TEXT NOT NULL,
    component TEXT NOT NULL
        CHECK (component = 'realtime'),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    event_json BLOB NOT NULL,
    event_digest TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, component, seq)
)";

// First published authenticated HeadCanonical sidecar shape (session schema
// migration v3). Released 0.8.10's v2 schema had neither the rewrite
// graph-edge column nor the component/metadata sidecar tables; no unreleased
// candidate shape is recognized or migrated here.
//
// Cells, states, deltas, and head lineage are immutable. `current` is the
// physical head's materialized key set; `refs` pins the exact physical and
// runtime metadata states. A ref's head token is the immutable token which
// created that state, not every later transcript-only head which reuses the
// same identity; that distinction is what makes an unchanged-metadata
// boundary a literal metadata-table no-write. The runtime validates every
// relationship inside the writing transaction. These tables deliberately
// carry no foreign keys: co-tenant migration and convergence pruning have
// different deletion orders, and neither may turn ordering into authority.
const CREATE_SESSION_HEAD_METADATA_CELLS_TABLE_SQL: &str = r"
CREATE TABLE session_head_metadata_cells (
    session_id TEXT NOT NULL,
    metadata_key TEXT NOT NULL,
    key_route BLOB NOT NULL CHECK (length(key_route) = 32),
    exact_value_digest TEXT NOT NULL,
    metadata_json BLOB NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, metadata_key, exact_value_digest)
)";

const CREATE_SESSION_HEAD_METADATA_CELLS_ROUTE_KEY_INDEX_SQL: &str = r"
CREATE INDEX session_head_metadata_cells_route_key_idx
ON session_head_metadata_cells(session_id, key_route, metadata_key)";

const CREATE_SESSION_HEAD_METADATA_CURRENT_TABLE_SQL: &str = r"
CREATE TABLE session_head_metadata_current (
    session_id TEXT NOT NULL,
    metadata_key TEXT NOT NULL,
    key_route BLOB NOT NULL CHECK (length(key_route) = 32),
    exact_value_digest TEXT NOT NULL,
    PRIMARY KEY (session_id, metadata_key)
)";

const CREATE_SESSION_HEAD_METADATA_STATES_TABLE_SQL: &str = r"
CREATE TABLE session_head_metadata_states (
    session_id TEXT NOT NULL,
    state_id TEXT NOT NULL,
    predecessor_state_id TEXT,
    identity_json BLOB NOT NULL,
    transition_id TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, state_id),
    UNIQUE (session_id, transition_id)
)";

const CREATE_SESSION_HEAD_METADATA_STATES_PREDECESSOR_INDEX_SQL: &str = r"
CREATE INDEX session_head_metadata_states_predecessor_idx
ON session_head_metadata_states(session_id, predecessor_state_id)";

const CREATE_SESSION_HEAD_METADATA_STATE_DELTAS_TABLE_SQL: &str = r"
CREATE TABLE session_head_metadata_state_deltas (
    session_id TEXT NOT NULL,
    state_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    metadata_key TEXT NOT NULL,
    key_route BLOB NOT NULL CHECK (length(key_route) = 32),
    predecessor_exact_value_digest TEXT,
    successor_exact_value_digest TEXT,
    PRIMARY KEY (session_id, state_id, ordinal),
    UNIQUE (session_id, state_id, metadata_key)
)";

const CREATE_SESSION_HEAD_METADATA_STATE_DELTAS_KEY_INDEX_SQL: &str = r"
CREATE INDEX session_head_metadata_state_deltas_key_idx
ON session_head_metadata_state_deltas(session_id, metadata_key, state_id)";

const CREATE_SESSION_HEAD_METADATA_REFS_TABLE_SQL: &str = r"
CREATE TABLE session_head_metadata_refs (
    session_id TEXT NOT NULL,
    owner TEXT NOT NULL
        CHECK (owner IN ('physical_head', 'runtime_boundary')),
    head_cas_token TEXT NOT NULL,
    state_id TEXT NOT NULL,
    PRIMARY KEY (session_id, owner)
)";

const CREATE_SESSION_HEAD_METADATA_HEAD_LINEAGE_TABLE_SQL: &str = r"
CREATE TABLE session_head_metadata_head_lineage (
    session_id TEXT NOT NULL,
    transition_id TEXT NOT NULL,
    predecessor_head_cas_token TEXT,
    successor_head_cas_token TEXT NOT NULL,
    predecessor_state_id TEXT,
    successor_state_id TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, transition_id),
    UNIQUE (session_id, successor_head_cas_token)
)";

const CREATE_SESSION_HEAD_METADATA_HEAD_LINEAGE_PREDECESSOR_INDEX_SQL: &str = r"
CREATE INDEX session_head_metadata_head_lineage_predecessor_idx
ON session_head_metadata_head_lineage(session_id, predecessor_head_cas_token)";

const CREATE_SESSION_HEAD_METADATA_HEAD_LINEAGE_SUCCESSOR_INDEX_SQL: &str = r"
CREATE INDEX session_head_metadata_head_lineage_successor_idx
ON session_head_metadata_head_lineage(session_id, successor_head_cas_token)";

fn system_time_millis(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

fn millis_to_system_time(value: i64) -> SystemTime {
    let millis = u64::try_from(value).unwrap_or_default();
    UNIX_EPOCH + Duration::from_millis(millis)
}

fn parse_session_id(raw: String) -> Result<SessionId, StoreError> {
    let uuid = Uuid::parse_str(&raw)
        .map_err(|err| StoreError::Internal(format!("invalid session_id '{raw}': {err}")))?;
    Ok(SessionId(uuid))
}

/// Open a session-store connection under the shared Primary profile (WAL,
/// `synchronous=FULL`, the shared busy timeout).
///
/// DDL-free since the storage unification: opening a connection no longer
/// plants the session tables, so co-tenant stores (schedule, runtime) stop
/// materializing empty session tables in their files — they open through
/// their own domain-preflighted openers. Callers apply the
/// [`SESSION_STORE_DOMAIN`] schema domain after opening; the same domain is
/// preflighted at open so an ineligible file is refused before the profile's
/// WAL conversion touches it.
pub fn open_connection(path: &Path) -> Result<Connection, StoreError> {
    open_connection_with_options(path, SqliteConnectionOptions::default())
}

/// [`open_connection`] with a per-store contention policy override.
pub fn open_connection_with_options(
    path: &Path,
    options: SqliteConnectionOptions,
) -> Result<Connection, StoreError> {
    meerkat_sqlite::open_with(
        path,
        meerkat_sqlite::ConnectionProfile::PRIMARY,
        meerkat_sqlite::OpenOptions {
            busy_timeout: Some(options.busy_timeout),
            // Schema-eligibility refusal must fire before the Primary
            // profile's journal-mode conversion mutates the file.
            schema_preflight: &[&SESSION_STORE_DOMAIN],
        },
    )
    .map_err(StoreError::from)
}

fn migration_0001_session_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(CREATE_SESSIONS_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSIONS_UPDATED_INDEX_SQL)?;
    tx.execute_batch(CREATE_SESSION_STRAND_MESSAGES_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_REWRITES_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEADS_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEADS_UPDATED_INDEX_SQL)?;
    Ok(())
}

fn migration_0002_strand_links(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(CREATE_SESSION_STRAND_LINKS_TABLE_SQL)
}

fn migration_0003_authenticated_head_sidecars(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(ADD_SESSION_REWRITES_GRAPH_EDGE_COLUMN_SQL)?;
    tx.execute_batch(CREATE_SESSION_COMPONENT_EVENTS_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_CELLS_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_CELLS_ROUTE_KEY_INDEX_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_CURRENT_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_STATES_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_STATES_PREDECESSOR_INDEX_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_STATE_DELTAS_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_STATE_DELTAS_KEY_INDEX_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_REFS_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_HEAD_LINEAGE_TABLE_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_HEAD_LINEAGE_PREDECESSOR_INDEX_SQL)?;
    tx.execute_batch(CREATE_SESSION_HEAD_METADATA_HEAD_LINEAGE_SUCCESSOR_INDEX_SQL)?;
    migrate_released_blob_envelopes(tx)?;
    migrate_released_head_envelopes(tx)
}

/// Complete the supported HeadCanonical v1-to-v2 crossing.
///
/// Session schema v3 installed the authenticated sidecar tables and converted
/// the exact released 0.8.10 row shape, but deliberately left migrated heads
/// in the inline, pre-component representation for RuntimeStore activation.
/// A v3 database could therefore expose a persisted HeadCanonical head which
/// `PreparedHeadCanonicalMutation` correctly refused, while the only
/// conversion entry point was the co-tenant runtime transaction. Advancing the
/// session domain to v4 makes that representation door explicit and usable by
/// every SQLite session-store composition.
///
/// The existing conversion helper is the authority here. For every supported
/// envelope head it verifies the stored CAS token, resolves and commits
/// the exact serialized row prefix, validates/backfills the compact rewrite
/// graph, then installs the component and metadata authorities before replacing
/// the head. Rows outside the supported envelope versions are not candidates for
/// this crossing. All conversion work happens inside this migration transaction,
/// so a failed proof leaves both the source head and schema version unchanged.
fn migration_0004_head_canonical_v2_authority(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    let session_ids = {
        let mut statement = tx.prepare(
            "SELECT session_id, version
             FROM session_heads
             ORDER BY session_id",
        )?;
        statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|(id, version)| {
                u32::try_from(version)
                    .ok()
                    .and_then(|version| {
                        meerkat_core::generated::session_persistence_version_authority::restore_session_envelope_version(version).ok()
                    })
                    .map(|_| id)
            })
            .collect::<Vec<_>>()
    };

    for raw_id in session_ids {
        let id = parse_session_id(raw_id.clone()).map_err(|error| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "head-canonical v1-to-v2 conversion found invalid session identity '{raw_id}': {error}"
                ),
            )))
        })?;
        let crossing = cross_head_canonical_authority_in_txn(tx, &id, None).map_err(|error| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("head-canonical v1-to-v2 conversion failed for session '{id}': {error}"),
            )))
        })?;
        let authority = crossing.authority().ok_or_else(|| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "head-canonical v1-to-v2 conversion lost session '{id}' while its head row was present"
                ),
            )))
        })?;
        if authority.head().id != id {
            return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "head-canonical v1-to-v2 conversion did not publish complete authority for session '{id}'"
                    ),
                ),
            )));
        }
    }
    Ok(())
}

fn invalid_released_head_envelope(
    session_id: &str,
    detail: impl std::fmt::Display,
) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("released 0.8.10 session head '{session_id}' is invalid: {detail}"),
    )))
}

fn released_session_document_from_head(
    session_id: &str,
    head_value: &serde_json::Value,
    serialized_rows: &[Vec<u8>],
    released_history: Option<&[u8]>,
) -> Result<Vec<u8>, rusqlite::Error> {
    let head = head_value
        .as_object()
        .ok_or_else(|| invalid_released_head_envelope(session_id, "head JSON is not an object"))?;
    let required = |key: &'static str| {
        head.get(key).ok_or_else(|| {
            invalid_released_head_envelope(
                session_id,
                format!("head JSON has no required '{key}' field"),
            )
        })
    };
    let version = required("version")?;
    let id = required("id")?;
    let created_at = required("created_at")?;
    let updated_at = required("updated_at")?;
    let metadata = required("metadata")?.as_object().ok_or_else(|| {
        invalid_released_head_envelope(session_id, "head metadata is not an object")
    })?;
    if released_history.is_some()
        && metadata.contains_key(meerkat_core::SESSION_TRANSCRIPT_HISTORY_STATE_KEY)
    {
        return Err(invalid_released_head_envelope(
            session_id,
            "released head unexpectedly carries inline transcript history",
        ));
    }
    let usage = required("usage")?;

    let mut document = Vec::new();
    document.extend_from_slice(br#"{"version":"#);
    serde_json::to_writer(&mut document, version)
        .map_err(|error| invalid_released_head_envelope(session_id, error))?;
    document.extend_from_slice(br#","id":"#);
    serde_json::to_writer(&mut document, id)
        .map_err(|error| invalid_released_head_envelope(session_id, error))?;
    document.extend_from_slice(br#","messages":["#);
    for (index, row) in serialized_rows.iter().enumerate() {
        if index > 0 {
            document.push(b',');
        }
        let mut deserializer = serde_json::Deserializer::from_slice(row);
        serde::de::IgnoredAny::deserialize(&mut deserializer)
            .map_err(|error| invalid_released_head_envelope(session_id, error))?;
        deserializer
            .end()
            .map_err(|error| invalid_released_head_envelope(session_id, error))?;
        document.extend_from_slice(row);
    }
    document.extend_from_slice(br#"],"created_at":"#);
    serde_json::to_writer(&mut document, created_at)
        .map_err(|error| invalid_released_head_envelope(session_id, error))?;
    document.extend_from_slice(br#","updated_at":"#);
    serde_json::to_writer(&mut document, updated_at)
        .map_err(|error| invalid_released_head_envelope(session_id, error))?;
    document.extend_from_slice(br#","metadata":"#);
    document.push(b'{');
    let mut wrote_metadata = false;
    for (key, value) in metadata {
        if wrote_metadata {
            document.push(b',');
        }
        serde_json::to_writer(&mut document, key)
            .map_err(|error| invalid_released_head_envelope(session_id, error))?;
        document.push(b':');
        serde_json::to_writer(&mut document, value)
            .map_err(|error| invalid_released_head_envelope(session_id, error))?;
        wrote_metadata = true;
    }
    if let Some(history) = released_history {
        if wrote_metadata {
            document.push(b',');
        }
        serde_json::to_writer(
            &mut document,
            meerkat_core::SESSION_TRANSCRIPT_HISTORY_STATE_KEY,
        )
        .map_err(|error| invalid_released_head_envelope(session_id, error))?;
        document.push(b':');
        document.extend_from_slice(history);
    }
    document.push(b'}');
    document.extend_from_slice(br#","usage":"#);
    serde_json::to_writer(&mut document, usage)
        .map_err(|error| invalid_released_head_envelope(session_id, error))?;
    document.push(b'}');
    Ok(document)
}

#[derive(Serialize)]
struct Released0810RevisionWire {
    revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent_revision: Option<String>,
    messages: Vec<Box<serde_json::value::RawValue>>,
    created_at: SystemTime,
}

#[derive(Serialize)]
struct Released0810HistoryWire {
    head: String,
    commits: Vec<serde_json::Value>,
    revisions: Vec<Released0810RevisionWire>,
    digest_format: u32,
}

fn verify_released_0810_rows_digest(
    session_id: &str,
    rows: &[Vec<u8>],
    expected: &str,
    label: &str,
) -> Result<(), rusqlite::Error> {
    let actual = meerkat_core::released_0810_transcript_serialized_rows_digest(rows)
        .map_err(|error| invalid_released_head_envelope(session_id, error))?;
    if actual != expected {
        return Err(invalid_released_head_envelope(
            session_id,
            format!("{label} digest mismatch: expected {expected}, actual {actual}"),
        ));
    }
    Ok(())
}

fn verify_released_0810_rewrite_row_digests(
    session_id: &str,
    row: &RewriteRow,
    parent_rows: &[Vec<u8>],
    child_rows: &[Vec<u8>],
) -> Result<(), rusqlite::Error> {
    if parent_rows.len() != row.commit.messages_before
        || child_rows.len() != row.commit.messages_after
    {
        return Err(invalid_released_head_envelope(
            session_id,
            "released rewrite physical bodies do not match the commit message counts",
        ));
    }
    verify_released_0810_rows_digest(
        session_id,
        parent_rows,
        &row.commit.parent_revision,
        "rewrite parent endpoint",
    )?;
    verify_released_0810_rows_digest(
        session_id,
        child_rows,
        &row.commit.revision,
        "rewrite child endpoint",
    )?;

    let (start, end) = row.commit.selection.bounds();
    let removed = end.checked_sub(start).ok_or_else(|| {
        invalid_released_head_envelope(session_id, "released rewrite selection is inverted")
    })?;
    if end > parent_rows.len() {
        return Err(invalid_released_head_envelope(
            session_id,
            "released rewrite selection exceeds its parent body",
        ));
    }
    let retained = row
        .commit
        .messages_before
        .checked_sub(removed)
        .ok_or_else(|| {
            invalid_released_head_envelope(
                session_id,
                "released rewrite removes more rows than its parent contains",
            )
        })?;
    let replacement_len = row
        .commit
        .messages_after
        .checked_sub(retained)
        .ok_or_else(|| {
            invalid_released_head_envelope(
                session_id,
                "released rewrite replacement length is invalid",
            )
        })?;
    let replacement_end = start.checked_add(replacement_len).ok_or_else(|| {
        invalid_released_head_envelope(session_id, "released rewrite replacement span overflows")
    })?;
    if replacement_end > child_rows.len() {
        return Err(invalid_released_head_envelope(
            session_id,
            "released rewrite replacement span exceeds its child body",
        ));
    }
    verify_released_0810_rows_digest(
        session_id,
        &parent_rows[start..end],
        &row.commit.original_span_digest,
        "rewrite original span",
    )?;
    verify_released_0810_rows_digest(
        session_id,
        &child_rows[start..replacement_end],
        &row.commit.replacement_digest,
        "rewrite replacement span",
    )
}

fn released_history_from_rewrite_rows(
    tx: &Transaction<'_>,
    head: &SessionHead,
    links: &StrandLinks,
) -> Result<Option<Vec<u8>>, rusqlite::Error> {
    if head.rewrite_count == 0 {
        return Ok(None);
    }
    let session_id = head.id.to_string();
    let indexed = indexed_rewrite_rows_range_in_txn(tx, &head.id, 0, head.rewrite_count)
        .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
    if u64::try_from(indexed.len()).ok() != Some(head.rewrite_count) {
        return Err(invalid_released_head_envelope(
            &session_id,
            "released rewrite table does not cover the advertised generation",
        ));
    }

    let mut child_parents = BTreeMap::new();
    for (index, row) in &indexed {
        if row.graph_edge_json.is_some() {
            return Err(invalid_released_head_envelope(
                &session_id,
                "released rewrite row already carries a current graph edge",
            ));
        }
        if child_parents
            .insert(
                row.commit.revision.clone(),
                row.commit.parent_revision.clone(),
            )
            .is_some_and(|existing| existing != row.commit.parent_revision)
        {
            return Err(invalid_released_head_envelope(
                &session_id,
                format!("rewrite occurrence {index} gives one revision two parents"),
            ));
        }
    }

    let mut revisions = Vec::new();
    let mut revision_bodies: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    let mut commits = Vec::with_capacity(indexed.len());
    for (expected_index, (index, row)) in indexed.iter().enumerate() {
        if *index
            != u64::try_from(expected_index)
                .map_err(|error| invalid_released_head_envelope(&session_id, error))?
        {
            return Err(invalid_released_head_envelope(
                &session_id,
                "released rewrite occurrences are not contiguous",
            ));
        }
        let parent_rows =
            resolve_strand_bytes_in_txn(tx, &head.id, &row.parent_strand, 0..row.parent_len, links)
                .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let child_rows =
            resolve_strand_bytes_in_txn(tx, &head.id, &row.strand, 0..row.strand_len, links)
                .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        verify_released_0810_rewrite_row_digests(&session_id, row, &parent_rows, &child_rows)?;

        for (revision, rows) in [
            (&row.commit.parent_revision, parent_rows),
            (&row.commit.revision, child_rows),
        ] {
            if let Some(existing) = revision_bodies.get(revision) {
                if existing != &rows {
                    return Err(invalid_released_head_envelope(
                        &session_id,
                        format!("released revision {revision} resolves to contradictory bodies"),
                    ));
                }
                continue;
            }
            let messages = rows
                .iter()
                .map(|row| {
                    serde_json::from_slice::<Box<serde_json::value::RawValue>>(row)
                        .map_err(|error| invalid_released_head_envelope(&session_id, error))
                })
                .collect::<Result<Vec<_>, _>>()?;
            revisions.push(Released0810RevisionWire {
                revision: revision.clone(),
                parent_revision: child_parents.get(revision).cloned(),
                messages,
                created_at: SystemTime::UNIX_EPOCH,
            });
            revision_bodies.insert(revision.clone(), rows);
        }

        let mut commit = serde_json::to_value(&row.commit)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        commit
            .as_object_mut()
            .ok_or_else(|| {
                invalid_released_head_envelope(&session_id, "rewrite commit is not an object")
            })?
            .remove("rewrite_generation");
        commits.push(commit);
    }
    let released_head = indexed
        .last()
        .map(|(_, row)| row.commit.revision.clone())
        .ok_or_else(|| {
            invalid_released_head_envelope(&session_id, "released rewrite history is empty")
        })?;
    serde_json::to_vec(&Released0810HistoryWire {
        head: released_head,
        commits,
        revisions,
        digest_format: 2,
    })
    .map(Some)
    .map_err(|error| invalid_released_head_envelope(&session_id, error))
}

fn validate_released_pending_rewrite_tail(
    tx: &Transaction<'_>,
    head: &SessionHead,
    links: &StrandLinks,
) -> Result<bool, rusqlite::Error> {
    let session_id = head.id.to_string();
    let recorded = rewrite_row_count_in_txn(tx, &head.id)
        .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
    if recorded == head.rewrite_count {
        return Ok(false);
    }
    let pending_end = head.rewrite_count.checked_add(1).ok_or_else(|| {
        invalid_released_head_envelope(&session_id, "released rewrite count overflowed")
    })?;
    if recorded != pending_end {
        return Err(invalid_released_head_envelope(
            &session_id,
            format!(
                "released rewrite table contains {recorded} rows for head generation {}",
                head.rewrite_count
            ),
        ));
    }
    let pending = indexed_rewrite_rows_range_in_txn(tx, &head.id, head.rewrite_count, pending_end)
        .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
    let [(rewrite_idx, row)] = pending.as_slice() else {
        return Err(invalid_released_head_envelope(
            &session_id,
            "released pending rewrite row is missing or duplicated",
        ));
    };
    if *rewrite_idx != head.rewrite_count
        || row.commit.rewrite_generation != 0
        || row.graph_edge_json.is_some()
        || row.commit.parent_revision != head.head_revision
        || row.parent_strand != head.strand
        || row.parent_len
            != u64::try_from(row.commit.messages_before)
                .map_err(|error| invalid_released_head_envelope(&session_id, error))?
        || row.strand != TranscriptStrandId::from_rewrite(&row.commit)
        || row.strand_len
            != u64::try_from(row.commit.messages_after)
                .map_err(|error| invalid_released_head_envelope(&session_id, error))?
    {
        return Err(invalid_released_head_envelope(
            &session_id,
            "released pending rewrite row is not the exact unadopted successor of the head",
        ));
    }
    let parent_rows =
        resolve_strand_bytes_in_txn(tx, &head.id, &row.parent_strand, 0..row.parent_len, links)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
    let child_rows =
        resolve_strand_bytes_in_txn(tx, &head.id, &row.strand, 0..row.strand_len, links)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
    verify_released_0810_rewrite_row_digests(&session_id, row, &parent_rows, &child_rows)?;
    let decode = |rows: &[Vec<u8>]| {
        rows.iter()
            .map(|bytes| {
                serde_json::from_slice::<Message>(bytes)
                    .map_err(|error| invalid_released_head_envelope(&session_id, error))
            })
            .collect::<Result<Vec<_>, _>>()
    };
    let parent = TranscriptRevisionBody {
        revision: row.commit.parent_revision.clone(),
        parent_revision: None,
        messages: decode(&parent_rows)?,
        created_at: SystemTime::UNIX_EPOCH,
    };
    let child = TranscriptRevisionBody {
        revision: row.commit.revision.clone(),
        parent_revision: Some(row.commit.parent_revision.clone()),
        messages: decode(&child_rows)?,
        created_at: SystemTime::UNIX_EPOCH,
    };
    meerkat_core::session::remap_proven_released_0810_rewrite_record(
        row.commit.clone(),
        parent,
        child,
        1,
    )
    .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
    Ok(true)
}

fn migrate_released_blob_envelopes(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    let released_blobs = {
        let mut statement = tx.prepare(
            "SELECT blob.session_id, blob.session_json
             FROM sessions AS blob
             WHERE NOT EXISTS (
                 SELECT 1 FROM session_heads AS head
                 WHERE head.session_id = blob.session_id
             )
             ORDER BY blob.session_id",
        )?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };

    for (session_id, source_document) in released_blobs {
        let value: serde_json::Value = serde_json::from_slice(&source_document)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let version = value.get("version").and_then(serde_json::Value::as_u64);
        if version != Some(2) {
            return Err(invalid_released_head_envelope(
                &session_id,
                format!(
                    "blob-only row has unsupported envelope version {}",
                    version.map_or_else(
                        || "missing or non-integer".to_string(),
                        |version| version.to_string()
                    )
                ),
            ));
        }
        let source_sha256: [u8; 32] = Sha256::digest(&source_document).into();
        let imported = meerkat_core::import_released_0810_session(&source_document)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let (session, receipt) = imported.into_parts();
        if session.id().to_string() != session_id
            || receipt.session_id() != session.id()
            || receipt.source_document_sha256() != &source_sha256
            || receipt.evidence() != Released0810ImportEvidence::StoreAuthorizationRequired
        {
            return Err(invalid_released_head_envelope(
                &session_id,
                "frozen importer receipt does not bind the exact blob-only source",
            ));
        }
        write_session_snapshot_in_txn(tx, &session)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
    }
    Ok(())
}

fn migrate_released_head_envelopes(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    let released_heads = {
        let mut statement = tx.prepare(
            "SELECT session_id, head_json, cas_token
             FROM session_heads
             WHERE version = ?1
             ORDER BY session_id",
        )?;
        statement
            .query_map(params![2_i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };

    for (session_id, head_json, stored_token) in released_heads {
        let head_value: serde_json::Value = serde_json::from_slice(&head_json)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let embedded_version = head_value
            .get("version")
            .and_then(serde_json::Value::as_u64);
        if embedded_version != Some(2) {
            return Err(invalid_released_head_envelope(
                &session_id,
                format!(
                    "row version is 2 but embedded head version is {}",
                    embedded_version.map_or_else(
                        || "missing or non-integer".to_string(),
                        |version| { version.to_string() }
                    )
                ),
            ));
        }
        let head: SessionHead = serde_json::from_value(head_value.clone())
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        if head.id.to_string() != session_id {
            return Err(invalid_released_head_envelope(
                &session_id,
                format!("embedded head identity is '{}'", head.id),
            ));
        }
        let released_token = format!("head-sha256:{:x}", Sha256::digest(&head_json));
        if released_token != stored_token {
            return Err(invalid_released_head_envelope(
                &session_id,
                "stored CAS token does not bind the exact released head",
            ));
        }

        let links = strand_links_in_txn(tx, &head.id)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        validate_strand_links_acyclic(&head.id, &links)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        validate_released_pending_rewrite_tail(tx, &head, &links)?;
        let serialized_rows =
            resolve_strand_bytes_in_txn(tx, &head.id, &head.strand, 0..head.message_count, &links)
                .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let released_message_count = u64::try_from(serialized_rows.len())
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        // This one-time O(document) boundary replays the frozen 0.8.10 digest
        // framing directly from exact physical row bytes. In particular it
        // retains producer spelling inside released RawValue slots, which a
        // current Message decode would irreversibly normalize. Live current
        // persistence never enters this verifier; the same transaction below
        // rebuilds the topology and mints current row/head authority.
        if released_message_count != head.message_count {
            return Err(invalid_released_head_envelope(
                &session_id,
                format!(
                    "resolved transcript does not cover the released head projection \
                     (count {released_message_count}/{})",
                    head.message_count
                ),
            ));
        }
        verify_released_0810_rows_digest(
            &session_id,
            &serialized_rows,
            &head.head_revision,
            "live head",
        )?;
        let released_history = released_history_from_rewrite_rows(tx, &head, &links)?;
        let source_document = released_session_document_from_head(
            &session_id,
            &head_value,
            &serialized_rows,
            released_history.as_deref(),
        )?;
        let source_sha256: [u8; 32] = Sha256::digest(&source_document).into();
        let imported = meerkat_core::import_released_0810_session(&source_document)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let (session, receipt) = imported.into_parts();
        if receipt.session_id() != &head.id
            || receipt.source_document_sha256() != &source_sha256
            || receipt.evidence() != Released0810ImportEvidence::StoreAuthorizationRequired
        {
            return Err(invalid_released_head_envelope(
                &session_id,
                "frozen importer receipt does not bind the exact released source",
            ));
        }

        let released_count = usize::try_from(head.message_count)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let released_messages = serialized_rows
            .iter()
            .map(|row| {
                serde_json::from_slice::<Message>(row)
                    .map_err(|error| invalid_released_head_envelope(&session_id, error))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if session.id() != &head.id
            || session.messages().len() < released_count
            || session.messages()[..released_count] != released_messages
        {
            return Err(invalid_released_head_envelope(
                &session_id,
                "frozen importer changed the released live transcript prefix",
            ));
        }
        for sql in [
            "DELETE FROM session_rewrites WHERE session_id = ?1",
            "DELETE FROM session_strand_links WHERE session_id = ?1",
            "DELETE FROM session_strand_messages WHERE session_id = ?1",
        ] {
            tx.execute(sql, params![head.id.to_string()])?;
        }
        // Released envelopes predate transcript retention (0.8.51), so this
        // stays the whole-graph layout and refuses a re-anchored graph.
        let (layout, current_head) = layout_for_blob_session(&session)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        persist_blob_strand_layout_in_txn(tx, &head.id, &layout)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let current_links = strand_links_in_txn(tx, &head.id)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        validate_strand_links_acyclic(&head.id, &current_links)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let settled = settle_resolved_strand_direct_in_txn(
            tx,
            &head.id,
            &current_head.strand,
            current_head.message_count,
            &current_links,
        )
        .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
        let expected_rows = session
            .messages()
            .iter()
            .map(|message| {
                serde_json::to_vec(message)
                    .map_err(|error| invalid_released_head_envelope(&session_id, error))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if current_head.id != head.id || settled != expected_rows {
            return Err(invalid_released_head_envelope(
                &session_id,
                "canonical rebuild changed the imported session or its current rows",
            ));
        }
        write_head_row_only_in_txn(tx, &current_head)
            .map_err(|error| invalid_released_head_envelope(&session_id, error))?;
    }
    Ok(())
}

fn initialize_current_session_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_session_schema(tx)?;
    migration_0002_strand_links(tx)?;
    migration_0003_authenticated_head_sidecars(tx)?;
    migration_0004_head_canonical_v2_authority(tx)?;
    migration_0005_transcript_retirements(tx)
}

fn migration_0005_transcript_retirements(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(CREATE_SESSION_TRANSCRIPT_RETIREMENTS_TABLE_SQL)
}

fn build_released_0_8_10_session_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_session_schema(tx)?;
    migration_0002_strand_links(tx)
}

/// Frozen physical DDL of the pre-ledger session store: the plain-CREATE
/// text that released binaries executed before the schema ledger existed.
/// Kept verbatim as the frozen source oracle; never used for new schema.
const RELEASED_PRE_FLOOR_SESSIONS_TABLE_SQL: &str = "CREATE TABLE sessions (
    session_id TEXT PRIMARY KEY,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    message_count INTEGER NOT NULL,
    total_tokens INTEGER NOT NULL,
    metadata_json TEXT NOT NULL,
    session_json BLOB NOT NULL
)";

const RELEASED_PRE_FLOOR_SESSIONS_UPDATED_INDEX_SQL: &str = "CREATE INDEX sessions_updated_idx
ON sessions(updated_at_ms DESC, session_id ASC)";

fn build_released_pre_floor_session_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(RELEASED_PRE_FLOOR_SESSIONS_TABLE_SQL)?;
    tx.execute_batch(RELEASED_PRE_FLOOR_SESSIONS_UPDATED_INDEX_SQL)
}

fn build_released_v3_session_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_session_schema(tx)?;
    migration_0002_strand_links(tx)?;
    migration_0003_authenticated_head_sidecars(tx)
}

const RELEASED_0_8_10_SESSION_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "sessions",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_strand_messages",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_strand_links",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_rewrites",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_heads",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "sessions_updated_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "session_heads_updated_idx",
    },
];

const RELEASED_V3_SESSION_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "sessions",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "sessions_updated_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_strand_messages",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_strand_links",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_rewrites",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_heads",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "session_heads_updated_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_component_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_head_metadata_cells",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "session_head_metadata_cells_route_key_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_head_metadata_current",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_head_metadata_states",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "session_head_metadata_states_predecessor_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_head_metadata_state_deltas",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "session_head_metadata_state_deltas_key_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_head_metadata_refs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "session_head_metadata_head_lineage",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "session_head_metadata_head_lineage_predecessor_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "session_head_metadata_head_lineage_successor_idx",
    },
];

const RELEASED_PRE_FLOOR_SESSION_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "sessions",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "sessions_updated_idx",
    },
];

/// Frozen source verifier for schema version 1: the pre-ledger catalog
/// (blob-only `sessions` table plus its update index, nothing else).
///
/// Pre-ledger binaries re-issued this DDL idempotently across releases, so
/// the stored CREATE text is not release-stable evidence. The physical
/// shape is verified exactly instead: column names, declared types,
/// constraints, primary-key positions, and the full index shape.
fn verify_released_pre_floor_session_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_structure(
        conn,
        &SESSION_STORE_DOMAIN,
        RELEASED_PRE_FLOOR_SESSION_OBJECTS,
        build_released_pre_floor_session_schema,
    )
}

/// Maintenance-prepare callback for the explicit pre-0.8.10 session bridge.
///
/// When the transaction's catalog is exactly the released pre-ledger
/// plain-CREATE shape (`verify_released_pre_floor_session_schema`), the two
/// legacy objects are rebuilt from the current migration-1 constants (the
/// post-migration convergence fingerprint compares the stored CREATE text)
/// and the remaining migration-1 objects are planted, so migrations
/// 2..=target run over a physical catalog identical to migration 1's output.
/// Every other catalog - a ledgered predecessor, the exact migration-1
/// shape, or the current schema - is left untouched.
pub fn prepare_pre_0_8_10_session_base_schema(
    tx: &Transaction<'_>,
) -> Result<meerkat_sqlite::MaintenancePrepareReport, rusqlite::Error> {
    if verify_released_pre_floor_session_schema(tx).is_err() {
        return Ok(meerkat_sqlite::MaintenancePrepareReport::default());
    }
    tx.execute_batch(
        "DROP INDEX sessions_updated_idx;
         ALTER TABLE sessions RENAME TO pre_floor_sessions_import;",
    )?;
    migration_0001_session_schema(tx)?;
    let changed = tx.execute(
        "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count,
             total_tokens, metadata_json, session_json)
         SELECT session_id, created_at_ms, updated_at_ms, message_count,
             total_tokens, metadata_json, session_json
         FROM pre_floor_sessions_import",
        [],
    )?;
    tx.execute_batch("DROP TABLE pre_floor_sessions_import")?;
    Ok(meerkat_sqlite::MaintenancePrepareReport::rewrote(changed))
}

fn verify_released_0_8_10_session_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &SESSION_STORE_DOMAIN,
        RELEASED_0_8_10_SESSION_OBJECTS,
        build_released_0_8_10_session_schema,
    )
}

fn verify_released_v3_session_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &SESSION_STORE_DOMAIN,
        RELEASED_V3_SESSION_OBJECTS,
        build_released_v3_session_schema,
    )
}

/// Schema v4 (the head-canonical v2 authority crossing) migrated data only,
/// so its released catalog is exactly v3's.
fn verify_released_v4_session_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &SESSION_STORE_DOMAIN,
        RELEASED_V3_SESSION_OBJECTS,
        build_released_v3_session_schema,
    )
}

/// The session store's schema domain in the per-file migration ledger.
pub const SESSION_STORE_DOMAIN: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
    name: "session-store",
    migrations: &[
        meerkat_sqlite::Migration {
            version: 1,
            name: "base-schema",
            apply: migration_0001_session_schema,
        },
        meerkat_sqlite::Migration {
            version: 2,
            name: "strand-supersession-links",
            apply: migration_0002_strand_links,
        },
        meerkat_sqlite::Migration {
            version: 3,
            name: "authenticated-head-sidecars",
            apply: migration_0003_authenticated_head_sidecars,
        },
        meerkat_sqlite::Migration {
            version: 4,
            name: "head-canonical-v2-authority",
            apply: migration_0004_head_canonical_v2_authority,
        },
        meerkat_sqlite::Migration {
            version: 5,
            name: "transcript-retirements",
            apply: migration_0005_transcript_retirements,
        },
    ],
    initialize_current: initialize_current_session_schema,
    allowed_existing_versions: &[1, 2, 3, 4, 5],
    bridge_recoverable_versions: &[1],
    released_predecessors: &[
        meerkat_sqlite::SchemaPredecessor {
            version: 1,
            verify: verify_released_pre_floor_session_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 2,
            verify: verify_released_0_8_10_session_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 3,
            verify: verify_released_v3_session_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 4,
            verify: verify_released_v4_session_schema,
        },
    ],
    owned_objects: &[
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "sessions",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "sessions_updated_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_strand_messages",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_strand_links",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_rewrites",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_heads",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "session_heads_updated_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_component_events",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_head_metadata_cells",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "session_head_metadata_cells_route_key_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_head_metadata_current",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_head_metadata_states",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "session_head_metadata_states_predecessor_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_head_metadata_state_deltas",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "session_head_metadata_state_deltas_key_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_head_metadata_refs",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_head_metadata_head_lineage",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "session_head_metadata_head_lineage_predecessor_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "session_head_metadata_head_lineage_successor_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "session_transcript_retirements",
        },
    ],
    retired_objects: &[],
};

#[cfg(test)]
#[allow(clippy::expect_used)]
mod schema_floor_tests {
    use super::*;

    fn pre_exact_head_canonical_v3() -> (Connection, SessionId, Vec<u8>, String) {
        let mut conn = Connection::open_in_memory().expect("open v3 fixture");
        let tx = conn.transaction().expect("v3 schema transaction");
        migration_0001_session_schema(&tx).expect("base schema");
        migration_0002_strand_links(&tx).expect("strand links");
        migration_0003_authenticated_head_sidecars(&tx).expect("v3 sidecars");
        tx.commit().expect("commit v3 schema");
        conn.execute_batch(
            "CREATE TABLE meerkat_schema (
                 domain TEXT PRIMARY KEY,
                 version INTEGER NOT NULL
             );
             INSERT INTO meerkat_schema VALUES ('session-store', 3);",
        )
        .expect("v3 ledger");

        let mut session = Session::new();
        session.push(Message::User(meerkat_core::types::UserMessage::text(
            "v1 physical row".to_string(),
        )));
        let id = session.id().clone();
        let tx = conn.transaction().expect("v1 head transaction");
        let strand = TranscriptStrandId::root();
        insert_strand_rows_in_txn(&tx, &id, &strand, 0, session.messages())
            .expect("insert exact v1 rows");
        let mut head = SessionHead::from_session(&session, strand, 0).expect("project v1 head");
        head.message_row_prefix = None;
        head.row_lineage_anchor = None;
        head.realtime_event_prefix = None;
        let token = write_head_row_only_in_txn(&tx, &head).expect("persist v1 head");
        tx.commit().expect("commit v1 head");
        let bytes = conn
            .query_row(
                "SELECT head_json FROM session_heads WHERE session_id = ?1",
                params![id.to_string()],
                |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
            )
            .expect("read v1 head bytes");
        (conn, id, bytes, token)
    }

    fn insert_head_with_versions(
        conn: &mut Connection,
        row_version: i64,
        embedded_version: u32,
    ) -> (SessionId, serde_json::Value, String) {
        let session = Session::new();
        let mut head = SessionHead::from_session(&session, TranscriptStrandId::root(), 0)
            .expect("project fixture head");
        let tx = conn.transaction().expect("head fixture transaction");
        write_head_row_only_in_txn(&tx, &head).expect("insert current session head");
        head.version = embedded_version;
        let head_json = serde_json::to_value(&head).expect("serialize fixture head");
        let token = session_head_cas_token(&head).expect("fixture head token");
        let id = head.id.clone();
        // Synthetic historical/future bytes enter through raw fixture SQL,
        // never through the current-version production writer.
        tx.execute(
            "UPDATE session_heads SET version = ?1, head_json = ?2, cas_token = ?3
             WHERE session_id = ?4",
            params![
                row_version,
                serde_json::to_vec(&head).expect("fixture head bytes"),
                token,
                id.to_string(),
            ],
        )
        .expect("plant synthetic row and embedded versions");
        tx.commit().expect("commit head fixture");
        (id, head_json, token)
    }

    fn raw_head(conn: &Connection, id: &SessionId) -> (i64, serde_json::Value, String) {
        conn.query_row(
            "SELECT version, head_json, cas_token
             FROM session_heads
             WHERE session_id = ?1",
            params![id.to_string()],
            |row| {
                let head_json = row.get::<_, JsonColumnBytes>(1)?.into_bytes();
                Ok((
                    row.get(0)?,
                    serde_json::from_slice(&head_json).expect("decode head JSON"),
                    row.get(2)?,
                ))
            },
        )
        .expect("read fixture head")
    }

    fn released_v2() -> Connection {
        let mut conn = Connection::open_in_memory().expect("open");
        let tx = conn.transaction().expect("tx");
        build_released_0_8_10_session_schema(&tx).expect("released schema");
        tx.commit().expect("commit");
        conn.execute_batch(
            "CREATE TABLE meerkat_schema (
                 domain TEXT PRIMARY KEY,
                 version INTEGER NOT NULL
             );
             INSERT INTO meerkat_schema VALUES ('session-store', 2);",
        )
        .expect("ledger");
        conn
    }

    fn callback_failure_session(applied: bool) -> Session {
        use meerkat_core::types::{AssistantBlock, ToolResult, TranscriptMessageIdentity};

        let run_id = meerkat_core::lifecycle::RunId::new();
        let mut session = Session::new();
        let assistant_message_id = session
            .append_external_assistant_blocks(
                ["failed", "callback"]
                    .into_iter()
                    .map(|id| AssistantBlock::ToolUse {
                        id: id.into(),
                        name: id.into(),
                        args: serde_json::value::RawValue::from_string(
                            "{ \"argument\" : [1, 2] }".into(),
                        )
                        .expect("exact argument spelling"),
                        meta: None,
                    })
                    .collect(),
                meerkat_core::StopReason::ToolUse,
                meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::Other,
                    "envelope-v3-fixture",
                    meerkat_core::Usage::default(),
                ),
            )
            .expect("public Session owner mints the assistant occurrence identity");
        let failure = serde_json::json!({
            "kind": "operation_observation_unavailable",
            "source_run_id": run_id,
            "assistant_message_id": assistant_message_id,
            "tool_use_order": ["failed", "callback"],
        });
        let failed = ToolResult::new("failed".into(), "observation unavailable\n".into(), true);
        let callback = ToolResult::new("callback".into(), "exact callback result\n".into(), false);
        if applied {
            session.push(Message::tool_results(vec![
                failed.clone(),
                callback.clone(),
            ]));
        }
        let state = if applied {
            serde_json::json!({
                "state": "applied",
                "tool_use_order": ["callback"],
                "results": [callback],
                "post_tool_messages_applied": false,
                "deferred_failure": failure,
            })
        } else {
            serde_json::json!({
                "state": "pending",
                "batch": {
                    "run_id": run_id,
                    "tool_use_order": ["failed", "callback"],
                    "pending_tool_use_ids": ["callback"],
                    "completed_results": [failed],
                    "session_effects": [],
                    "async_ops": [],
                    "deferred_failure": failure,
                },
            })
        };
        // Synthetic persisted callback facts, not a released capture. Decode
        // and classify them through the existing public Session owner.
        let mut document = serde_json::to_value(&session).expect("fixture document");
        // The public append owns occurrence identity; this synthetic fixture
        // supplies the same run binding retained by its deferred failure.
        document["messages"][0]["identity"] =
            serde_json::to_value(TranscriptMessageIdentity::default().with_run_id(run_id))
                .expect("fixture run binding");
        document["metadata"]["session_pending_callback_batch_v1"] = state;
        let session: Session = serde_json::from_value(document).expect("fixture Session");
        assert_eq!(
            session
                .classify_callback_result_ingress(&[callback])
                .expect("synthetic callback facts satisfy the real owner"),
            if applied {
                meerkat_core::session::CallbackResultIngress::AlreadyApplied
            } else {
                meerkat_core::session::CallbackResultIngress::Pending {
                    pending_tool_use_ids: vec!["callback".into()],
                }
            }
        );
        session
    }

    async fn synthetic_envelope_v3_head(
        applied: bool,
    ) -> (tempfile::TempDir, Session, SessionHead) {
        let directory = tempfile::TempDir::new().expect("v3 envelope fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let store = SqliteSessionStore::open(&path).expect("create current store schema");
        let session = callback_failure_session(applied);
        let root = PreparedHeadCanonicalMutation::prepare_root(&session)
            .expect("prepare authenticated callback fixture");
        store
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist exact transcript and authenticated metadata");

        let mut head = root.successor_head().clone();
        head.version = 3;
        let token = session_head_cas_token(&head).expect("original v3 CAS");
        let connection = open_connection(&path).expect("plant old envelope fixture");
        // This is a synthetic v3 row over real current physical authorities.
        // Recompute the original CAS after changing the envelope; metadata
        // cells and exact transcript rows remain the prepared writer's bytes.
        connection
            .execute(
                "UPDATE session_heads SET version = 3, head_json = ?1, cas_token = ?2
                 WHERE session_id = ?3",
                params![
                    serde_json::to_vec(&head).expect("synthetic v3 head bytes"),
                    token,
                    session.id().to_string(),
                ],
            )
            .expect("plant physical JSON and SQL v3 with a valid original CAS");
        (directory, session, head)
    }

    fn raw_head_bytes(conn: &Connection, id: &SessionId) -> (i64, Vec<u8>, String) {
        conn.query_row(
            "SELECT version, head_json, cas_token FROM session_heads WHERE session_id = ?1",
            params![id.to_string()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                    row.get(2)?,
                ))
            },
        )
        .expect("read exact physical head")
    }

    #[tokio::test]
    async fn envelope_v3_head_read_preserves_cas_then_real_advance_writes_v4() {
        for applied in [false, true] {
            let (directory, original, old_head) = synthetic_envelope_v3_head(applied).await;
            let path = directory.path().join("sessions.sqlite3");
            let connection = open_connection(&path).expect("inspect old physical head");
            let original_row = raw_head_bytes(&connection, original.id());
            assert_eq!(original_row.0, 3);
            assert_eq!(
                original_row.2,
                session_head_cas_token(&old_head).expect("valid original CAS")
            );
            let store = SqliteSessionStore::open(&path).expect("reopen supported old envelope");
            let observed = store
                .load_head(original.id())
                .await
                .expect("read original physical head")
                .expect("head exists");
            assert_eq!(observed.version, 3);
            let verified = store
                .materialize_head(&observed)
                .await
                .expect("original CAS verifies before semantic version migration");
            let mut loaded = store
                .load(original.id())
                .await
                .expect("full supported v3 read")
                .expect("session exists");
            assert_eq!(loaded.version(), meerkat_core::SESSION_VERSION);
            assert_eq!(verified.session().version(), meerkat_core::SESSION_VERSION);
            assert_eq!(loaded.metadata(), original.metadata());
            assert_eq!(
                serde_json::to_vec(loaded.messages()).expect("loaded exact messages"),
                serde_json::to_vec(original.messages()).expect("original exact messages")
            );
            assert_eq!(raw_head_bytes(&connection, original.id()), original_row);

            if applied {
                loaded.push(Message::User(meerkat_core::UserMessage::text(
                    "post-upgrade append",
                )));
            } else {
                loaded.set_metadata("application_checkpoint", serde_json::json!("advanced"));
            }
            let successor = PreparedHeadCanonicalMutation::prepare(&loaded, Some(observed))
                .expect("prepare successor against the original v3 CAS");
            assert_eq!(
                successor.predecessor_head_token(),
                Some(original_row.2.as_str())
            );
            let token = store
                .apply_prepared_head_canonical_mutation(&successor)
                .await
                .expect("advance exact old authority to a current successor");
            assert_ne!(token, original_row.2);
            assert_eq!(successor.successor_head().version, 4);
            assert_eq!(
                token,
                session_head_cas_token(successor.successor_head()).expect("valid successor CAS")
            );
            let (sql_version, head_json, stored_token) = raw_head(&connection, original.id());
            assert_eq!(sql_version, 4);
            assert_eq!(head_json["version"], 4);
            assert_eq!(stored_token, token);
            drop(store);

            let reopened = SqliteSessionStore::open(&path).expect("reopen advanced store");
            let saved = reopened
                .load(original.id())
                .await
                .expect("load advanced session")
                .expect("advanced session exists");
            assert_eq!(saved.version(), meerkat_core::SESSION_VERSION);
            assert_eq!(saved.metadata(), loaded.metadata());
            assert_eq!(saved.messages(), loaded.messages());
            let document: serde_json::Value =
                serde_json::from_slice(&saved.to_persisted_bytes().expect("save full envelope"))
                    .expect("full envelope JSON");
            assert_eq!(document["version"], 4);
        }
    }

    #[tokio::test]
    async fn envelope_v3_head_corrupt_original_cas_refuses_without_rewriting() {
        let (directory, original, old_head) = synthetic_envelope_v3_head(true).await;
        let path = directory.path().join("sessions.sqlite3");
        let connection = open_connection(&path).expect("corrupt fixture connection");
        connection
            .execute(
                "UPDATE session_heads SET cas_token = 'corrupt-original-cas' WHERE session_id = ?1",
                params![original.id().to_string()],
            )
            .expect("corrupt only the original physical CAS");
        let corrupted = raw_head_bytes(&connection, original.id());
        let store = SqliteSessionStore::open(&path).expect("open does not rewrite historical rows");
        assert!(matches!(
            store.load(original.id()).await,
            Err(SessionStoreError::Corrupted(id)) if &id == original.id()
        ));
        assert!(matches!(
            store.materialize_head(&old_head).await,
            Err(SessionStoreError::Corrupted(id)) if &id == original.id()
        ));
        assert_eq!(
            raw_head_bytes(&connection, original.id()),
            corrupted,
            "rejected original authority cannot be laundered into a current CAS"
        );
    }

    #[test]
    fn exact_released_v2_upgrades_to_current() {
        let mut conn = released_v2();
        let report = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
            .expect("upgrade");
        assert_eq!(report.from_version, 2);
        assert_eq!(report.to_version, SESSION_STORE_DOMAIN.supported_version());
    }

    /// The exact catalog of a realm created before the schema ledger: the
    /// two plain-CREATE session objects, nothing else, and no ledger table.
    const PRE_FLOOR_PLAIN_CREATE_FIXTURE_SQL: &str = "CREATE TABLE sessions (
         session_id TEXT PRIMARY KEY,
         created_at_ms INTEGER NOT NULL,
         updated_at_ms INTEGER NOT NULL,
         message_count INTEGER NOT NULL,
         total_tokens INTEGER NOT NULL,
         metadata_json TEXT NOT NULL,
         session_json BLOB NOT NULL
     );
     CREATE INDEX sessions_updated_idx
     ON sessions(updated_at_ms DESC, session_id ASC);";

    fn pre_floor_fixture_conn(fixture_sql: &str) -> Connection {
        let conn = Connection::open_in_memory().expect("open pre-floor fixture");
        conn.execute_batch(fixture_sql).expect("pre-floor ddl");
        conn
    }

    fn released_v2_session_row() -> (String, String, Vec<u8>) {
        let mut session = Session::new();
        session.push(Message::User(meerkat_core::UserMessage::text(
            "pre-floor plain-create fixture",
        )));
        let session_id = session.id().to_string();
        let mut document = serde_json::to_value(&session).expect("session document");
        document["version"] = serde_json::json!(2);
        let source = serde_json::to_vec(&document).expect("serialize session document");
        let _released_session = meerkat_core::import_released_0810_session(&source)
            .expect("fixture must be an exact released-v2 session document");
        let metadata = serde_json::to_string(session.metadata()).expect("metadata");
        (session_id, metadata, source)
    }

    fn bridge_pre_floor(
        conn: &mut Connection,
    ) -> Result<meerkat_sqlite::MaintenanceBridgeReport, meerkat_sqlite::SqliteStoreError> {
        meerkat_core::with_pre_floor_provider_image_metadata_import(|| {
            meerkat_sqlite::bridge_unledgered_domain(
                conn,
                &SESSION_STORE_DOMAIN,
                SESSION_STORE_DOMAIN.supported_version(),
                &[1],
                Some(prepare_pre_0_8_10_session_base_schema),
            )
        })
    }

    #[test]
    fn pre_floor_plain_create_catalog_bridges_to_current() {
        let mut conn = pre_floor_fixture_conn(PRE_FLOOR_PLAIN_CREATE_FIXTURE_SQL);
        let (session_id, metadata, source) = released_v2_session_row();
        conn.execute(
            "INSERT INTO sessions VALUES (?1, 0, 0, 1, 0, ?2, ?3)",
            params![session_id, metadata, source],
        )
        .expect("legacy session row");

        let report = bridge_pre_floor(&mut conn).expect("plain-create pre-floor catalog bridges");
        assert_eq!(report.from_version, 1);
        assert_eq!(report.to_version, SESSION_STORE_DOMAIN.supported_version());
        assert_eq!(report.prepared, 1, "one legacy session row is rebuilt");

        // Usable through the current version chain: ordinary migration
        // application is a fingerprint-verified no-op and the row survived.
        let ledger = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
            .expect("current chain accepts the bridged catalog");
        assert!(!ledger.migrated());
        let stored: String = conn
            .query_row("SELECT session_id FROM sessions", [], |row| row.get(0))
            .expect("bridged session row");
        assert_eq!(stored, session_id);
    }

    #[track_caller]
    fn assert_pre_floor_refused(fixture_sql: &str) {
        let mut conn = pre_floor_fixture_conn(fixture_sql);
        let error = bridge_pre_floor(&mut conn).expect_err("structural deviation must refuse");
        assert!(
            matches!(
                error,
                meerkat_sqlite::SqliteStoreError::UnledgeredSchemaNoMatch { .. }
            ),
            "expected UnledgeredSchemaNoMatch, found {error:?}"
        );
    }

    #[test]
    fn pre_floor_catalog_with_wrong_column_type_stays_refused() {
        assert_pre_floor_refused(
            "CREATE TABLE sessions (
                 session_id TEXT PRIMARY KEY,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 message_count INTEGER NOT NULL,
                 total_tokens TEXT NOT NULL,
                 metadata_json TEXT NOT NULL,
                 session_json BLOB NOT NULL
             );
             CREATE INDEX sessions_updated_idx
             ON sessions(updated_at_ms DESC, session_id ASC);",
        );
    }

    #[test]
    fn pre_floor_catalog_missing_index_stays_refused() {
        assert_pre_floor_refused(
            "CREATE TABLE sessions (
                 session_id TEXT PRIMARY KEY,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 message_count INTEGER NOT NULL,
                 total_tokens INTEGER NOT NULL,
                 metadata_json TEXT NOT NULL,
                 session_json BLOB NOT NULL
             );",
        );
    }

    #[test]
    fn pre_floor_catalog_with_wrong_index_shape_stays_refused() {
        assert_pre_floor_refused(
            "CREATE TABLE sessions (
                 session_id TEXT PRIMARY KEY,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 message_count INTEGER NOT NULL,
                 total_tokens INTEGER NOT NULL,
                 metadata_json TEXT NOT NULL,
                 session_json BLOB NOT NULL
             );
             CREATE INDEX sessions_updated_idx
             ON sessions(updated_at_ms ASC, session_id ASC);",
        );
    }

    #[test]
    fn v3_pre_exact_head_crosses_to_append_ready_v2_authority_atomically() {
        let (mut conn, id, source_head_bytes, source_token) = pre_exact_head_canonical_v3();

        let report = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
            .expect("cross v1 head to v2 authority");

        assert_eq!(
            (report.from_version, report.to_version),
            (3, SESSION_STORE_DOMAIN.supported_version())
        );
        let tx = conn
            .transaction()
            .expect("verify converted head transaction");
        let (head, stored_token) = head_row_in_txn(&tx, &id)
            .expect("read converted head")
            .expect("converted head exists");
        assert_ne!(
            stored_token, source_token,
            "conversion must rotate authority"
        );
        assert_eq!(
            stored_token,
            session_head_cas_token(&head).expect("converted head token")
        );
        assert!(head.message_row_prefix.is_some());
        assert!(head.row_lineage_anchor.is_some());
        assert!(head.realtime_event_prefix.is_some());
        assert!(head.metadata_identity().is_some());
        let verified = verify_physical_head_canonical_in_txn(&tx, &head)
            .expect("converted head verifies against exact rows and sidecars");
        let mut continued = verified.session().as_ref().clone();
        continued.push(Message::User(meerkat_core::types::UserMessage::text(
            "ordinary append".to_string(),
        )));
        PreparedHeadCanonicalMutation::prepare(&continued, Some(head))
            .expect("converted head admits an ordinary prepared append");
        assert_ne!(
            tx.query_row(
                "SELECT head_json FROM session_heads WHERE session_id = ?1",
                params![id.to_string()],
                |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
            )
            .expect("read converted head bytes"),
            source_head_bytes,
            "the source head must be replaced only after complete authority is ready"
        );
    }

    #[test]
    fn typed_head_crossing_reports_conversion_then_reverified_current_authority() {
        let (mut conn, id, _source_head_bytes, source_token) = pre_exact_head_canonical_v3();

        let tx = conn.transaction().expect("typed conversion transaction");
        let converted = cross_head_canonical_authority_in_txn(&tx, &id, None)
            .expect("typed crossing converts pre-exact authority");
        assert!(matches!(
            &converted,
            HeadCanonicalAuthorityCrossing::Converted(_)
        ));
        let converted_token = converted
            .authority()
            .expect("converted authority")
            .head_token()
            .to_string();
        assert_ne!(converted_token, source_token);
        tx.commit().expect("commit typed conversion");

        let tx = conn.transaction().expect("typed retry transaction");
        let current = cross_head_canonical_authority_in_txn(&tx, &id, None)
            .expect("typed crossing reverifies current authority");
        assert!(matches!(
            &current,
            HeadCanonicalAuthorityCrossing::AlreadyCurrent(_)
        ));
        assert_eq!(
            current.authority().expect("current authority").head_token(),
            converted_token.as_str()
        );
        tx.commit().expect("commit typed retry");
    }

    #[test]
    fn store_activation_crosses_sparse_legacy_blob_and_pre_exact_head_atomically()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut conn, head_id, _source_head_bytes, _source_token) = pre_exact_head_canonical_v3();
        let blob_id = SessionId::parse("ffffffff-ffff-ffff-ffff-ffffffffffff")?;
        assert!(head_id.to_string() < blob_id.to_string());
        let mut blob_session = Session::with_id(blob_id.clone());
        blob_session.push(Message::User(meerkat_core::types::UserMessage::text(
            "legacy blob row".to_string(),
        )));
        let tx = conn.transaction()?;
        write_session_snapshot_in_txn(&tx, &blob_session)?;
        tx.commit()?;

        let tx = conn.transaction()?;
        let activation = activate_head_canonical_store_in_txn(&tx, None)?;
        let HeadCanonicalStoreActivation::Activated(crossings) = activation else {
            return Err("SQLite HeadCanonical activation must be applicable".into());
        };
        assert_eq!(crossings.len(), 2);
        assert!(
            crossings
                .iter()
                .all(|crossing| matches!(crossing, HeadCanonicalAuthorityCrossing::Converted(_)))
        );
        assert_eq!(
            crossings[0]
                .authority()
                .ok_or("first crossing must carry verified authority")?
                .head()
                .id,
            head_id
        );
        assert_eq!(
            crossings[1]
                .authority()
                .ok_or("second crossing must carry verified authority")?
                .head()
                .id,
            blob_id
        );
        tx.commit()?;

        let tx = conn.transaction()?;
        let (blob_head, blob_token) =
            head_row_in_txn(&tx, &blob_id)?.ok_or("sparse blob must now have a physical head")?;
        assert_eq!(session_head_cas_token(&blob_head)?, blob_token);
        verify_physical_head_canonical_in_txn(&tx, &blob_head)?;
        tx.commit()?;
        Ok(())
    }

    #[test]
    fn store_activation_rolls_back_earlier_crossing_when_later_identity_is_invalid() {
        let (mut conn, head_id, source_head_bytes, source_token) = pre_exact_head_canonical_v3();
        let blob_id = SessionId::parse("ffffffff-ffff-ffff-ffff-ffffffffffff")
            .expect("fixed legacy blob identity");
        let blob_session = Session::with_id(blob_id.clone());
        let tx = conn.transaction().expect("legacy blob transaction");
        write_session_snapshot_in_txn(&tx, &blob_session).expect("insert legacy blob row");
        tx.execute(
            "UPDATE sessions SET session_id = 'zzzz-invalid' WHERE session_id = ?1",
            params![blob_id.to_string()],
        )
        .expect("corrupt later physical identity");
        tx.commit()
            .expect("commit invalid physical identity fixture");

        let tx = conn.transaction().expect("bulk activation transaction");
        activate_head_canonical_store_in_txn(&tx, None)
            .expect_err("invalid later census identity must abort the full activation");
        drop(tx);

        let (head_bytes, token) = conn
            .query_row(
                "SELECT head_json, cas_token FROM session_heads WHERE session_id = ?1",
                params![head_id.to_string()],
                |row| {
                    Ok((
                        row.get::<_, JsonColumnBytes>(0)?.into_bytes(),
                        row.get::<_, String>(1)?,
                    ))
                },
            )
            .expect("read rolled-back source head");
        assert_eq!(token, source_token);
        assert_eq!(
            head_bytes, source_head_bytes,
            "a later census failure must roll back every earlier crossing"
        );
    }

    #[test]
    fn v3_current_authority_migration_preserves_referenced_head_token_and_bytes() {
        let (mut conn, id, _source_head_bytes, _source_token) = pre_exact_head_canonical_v3();
        let tx = conn
            .transaction()
            .expect("prepare current authority transaction");
        let converted = cross_head_canonical_authority_in_txn(&tx, &id, None)
            .expect("prepare current authority before schema crossing");
        let referenced_token = converted
            .authority()
            .expect("prepared authority")
            .head_token()
            .to_string();
        tx.commit().expect("commit prepared current authority");
        let referenced_head_bytes = conn
            .query_row(
                "SELECT head_json FROM session_heads WHERE session_id = ?1",
                params![id.to_string()],
                |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
            )
            .expect("read referenced current head bytes");

        let report = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
            .expect("advance schema around current authority");

        assert_eq!(
            (report.from_version, report.to_version),
            (3, SESSION_STORE_DOMAIN.supported_version())
        );
        let tx = conn
            .transaction()
            .expect("read preserved authority transaction");
        let (head, stored_token) = head_row_in_txn(&tx, &id)
            .expect("read preserved authority")
            .expect("preserved authority exists");
        assert_eq!(stored_token, referenced_token);
        assert_eq!(
            tx.query_row(
                "SELECT head_json FROM session_heads WHERE session_id = ?1",
                params![id.to_string()],
                |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
            )
            .expect("read preserved head bytes"),
            referenced_head_bytes
        );
        verify_physical_head_canonical_in_txn(&tx, &head)
            .expect("preserved authority remains fully verified");
    }

    #[test]
    fn v3_unproved_source_rows_roll_back_head_sidecars_and_schema_floor() {
        let (mut conn, id, source_head_bytes, _source_token) = pre_exact_head_canonical_v3();
        let tampered = serde_json::to_vec(&Message::User(meerkat_core::types::UserMessage::text(
            "tampered physical row".to_string(),
        )))
        .expect("serialize tampered row");
        conn.execute(
            "UPDATE session_strand_messages
             SET message_json = ?1
             WHERE session_id = ?2 AND seq = 0",
            params![tampered, id.to_string()],
        )
        .expect("corrupt exact source row");

        let error = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
            .expect_err("unproved v1 authority must refuse");

        assert!(
            error.to_string().contains("v1-to-v2 conversion failed"),
            "unexpected conversion error: {error}"
        );
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, SESSION_STORE_DOMAIN.name)
                .expect("schema ledger"),
            Some(3),
            "failed conversion must not stamp v4"
        );
        assert_eq!(
            conn.query_row(
                "SELECT head_json FROM session_heads WHERE session_id = ?1",
                params![id.to_string()],
                |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
            )
            .expect("read rolled-back head bytes"),
            source_head_bytes,
            "failed conversion must leave source head bytes intact"
        );
        for table in [
            "session_component_events",
            "session_head_metadata_cells",
            "session_head_metadata_current",
            "session_head_metadata_states",
            "session_head_metadata_state_deltas",
            "session_head_metadata_refs",
            "session_head_metadata_head_lineage",
        ] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .expect("count rolled-back sidecar rows");
            assert_eq!(count, 0, "failed conversion must roll back {table}");
        }
    }

    #[test]
    fn exact_released_v2_head_document_imports_atomically_with_schema_floor() {
        let mut conn = released_v2();
        let (id, _, released_token) = insert_head_with_versions(&mut conn, 2, 2);

        let report = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
            .expect("upgrade");

        assert_eq!(
            (report.from_version, report.to_version),
            (2, SESSION_STORE_DOMAIN.supported_version())
        );
        let (row_version, migrated_json, migrated_token) = raw_head(&conn, &id);
        assert_eq!(
            row_version,
            i64::from(meerkat_core::SESSION_ENVELOPE_BASELINE_VERSION),
            "the indexed row envelope advances in the migration transaction"
        );
        let migrated: SessionHead =
            serde_json::from_value(migrated_json).expect("deserialize migrated head");
        assert_eq!(
            migrated.version,
            meerkat_core::SESSION_ENVELOPE_BASELINE_VERSION
        );
        assert_eq!(migrated.id, id);
        assert!(
            migrated.message_row_prefix.is_some() && migrated.row_lineage_anchor.is_some(),
            "the frozen import must publish a fully materializable current head"
        );
        assert_ne!(
            migrated_token, released_token,
            "the CAS token must advance with the imported current authority"
        );
        assert_eq!(
            migrated_token,
            session_head_cas_token(&migrated).expect("current migrated token")
        );
    }

    #[test]
    fn released_v2_migration_leaves_non_v2_head_envelopes_byte_semantically_unchanged() {
        let mut conn = released_v2();
        let (older_id, older_json, older_token) = insert_head_with_versions(&mut conn, 1, 1);
        let (released_id, _, _) = insert_head_with_versions(&mut conn, 2, 2);
        let future_version = meerkat_core::SESSION_VERSION + 1;
        let (future_id, future_json, future_token) =
            insert_head_with_versions(&mut conn, i64::from(future_version), future_version);

        let report = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
            .expect("v2 to current");
        assert_eq!(
            (report.from_version, report.to_version),
            (2, SESSION_STORE_DOMAIN.supported_version())
        );

        assert_eq!(raw_head(&conn, &older_id), (1, older_json, older_token));
        assert_eq!(
            raw_head(&conn, &future_id),
            (i64::from(future_version), future_json, future_token)
        );
        assert_eq!(
            raw_head(&conn, &released_id).0,
            i64::from(meerkat_core::SESSION_ENVELOPE_BASELINE_VERSION)
        );
    }

    #[test]
    fn released_v2_schema_rejects_a_nonreleased_head_envelope_without_stamping_current() {
        let mut conn = released_v2();
        let (id, original_json, original_token) =
            insert_head_with_versions(&mut conn, 2, meerkat_core::SESSION_VERSION);

        let error = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
            .expect_err("row/header version disagreement is not released 0.8.10");

        assert!(
            error.to_string().contains(&format!(
                "row version is 2 but embedded head version is {}",
                meerkat_core::SESSION_VERSION
            )),
            "unexpected migration error: {error}"
        );
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, SESSION_STORE_DOMAIN.name)
                .expect("schema ledger"),
            Some(2),
            "failed conversion must roll back the schema floor"
        );
        assert_eq!(
            raw_head(&conn, &id),
            (2, original_json, original_token),
            "failed conversion must leave the head row untouched"
        );
    }

    #[test]
    fn released_v2_schema_rejects_a_mismatched_head_identity_without_stamping_current() {
        let mut conn = released_v2();
        let (embedded_id, original_json, original_token) =
            insert_head_with_versions(&mut conn, 2, 2);
        let row_id = Session::new().id().clone();
        conn.execute(
            "UPDATE session_heads SET session_id = ?1 WHERE session_id = ?2",
            params![row_id.to_string(), embedded_id.to_string()],
        )
        .expect("install mismatched row identity");

        let error = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
            .expect_err("released row identity must bind the embedded head");

        assert!(
            error
                .to_string()
                .contains(&format!("embedded head identity is '{embedded_id}'")),
            "unexpected migration error: {error}"
        );
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, SESSION_STORE_DOMAIN.name)
                .expect("schema ledger"),
            Some(2),
            "identity mismatch must roll back the schema floor"
        );
        assert_eq!(
            raw_head(&conn, &row_id),
            (2, original_json, original_token),
            "identity mismatch must leave the head row untouched"
        );
    }

    #[test]
    fn released_v2_final_column_table_and_index_collisions_are_refused_unmutated() {
        for collision in [
            "ALTER TABLE session_rewrites ADD COLUMN graph_edge_json BLOB",
            "CREATE TABLE session_component_events (candidate INTEGER)",
            "CREATE INDEX session_head_metadata_states_predecessor_idx
                 ON session_heads(session_id)",
        ] {
            let mut conn = released_v2();
            conn.execute_batch(collision).expect("collision");
            let err = meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)
                .expect_err("refuse collision");
            assert!(matches!(
                err,
                meerkat_sqlite::SqliteStoreError::SchemaFingerprintMismatch { version: 2, .. }
            ));
            assert_eq!(
                meerkat_sqlite::domain_version(&conn, SESSION_STORE_DOMAIN.name).expect("ledger"),
                Some(2)
            );
        }
    }
}

/// Open a connection and bring the session-store schema domain up to date.
fn open_session_connection(
    path: &Path,
    options: SqliteConnectionOptions,
) -> Result<Connection, StoreError> {
    let mut conn = open_connection_with_options(path, options)?;
    meerkat_sqlite::apply_domain_migrations(&mut conn, &SESSION_STORE_DOMAIN)?;
    Ok(conn)
}

pub fn begin_immediate_transaction(conn: &mut Connection) -> Result<Transaction<'_>, StoreError> {
    begin_immediate_transaction_with_options(conn, SqliteConnectionOptions::default())
}

pub fn begin_immediate_transaction_with_options(
    conn: &mut Connection,
    _options: SqliteConnectionOptions,
) -> Result<Transaction<'_>, StoreError> {
    // rusqlite's configured busy handler performs the bounded retry while
    // BEGIN IMMEDIATE waits for the WAL writer. Keeping it on the connection
    // makes the policy apply consistently to begin, statements, and commit.
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(StoreError::from)
}

/// Bring the session-store schema domain up to date on an already-open
/// connection.
///
/// Routes through the shared migration ledger ([`SESSION_STORE_DOMAIN`]):
/// the domain version is checked and stamped in the same transaction as the
/// DDL, and a file stamped by a newer binary is refused typed
/// ([`StoreError::SchemaFromTheFuture`]) before anything runs. There is no
/// unledgered DDL entry point.
pub fn ensure_schema(conn: &mut Connection) -> Result<(), StoreError> {
    meerkat_sqlite::apply_domain_migrations(conn, &SESSION_STORE_DOMAIN)?;
    Ok(())
}

pub fn write_session_snapshot_in_txn(
    tx: &Transaction<'_>,
    session: &Session,
) -> Result<(), StoreError> {
    let session_id = session.id().to_string();
    let metadata_json = serde_json::to_string(session.metadata())?;
    // Encode + midstate admission are one core-owned operation: in-process
    // reads of these exact bytes adopt the warm digest midstates instead of
    // reseeding them with O(document) canonical passes.
    let session_json = session.to_persisted_bytes()?;
    // Derived projection counters must round-trip through the durable i64
    // columns without loss. A count that exceeds i64::MAX is itself an
    // impossible state, so fail closed rather than silently clamping to a
    // fabricated maximum (terminal-truth store-metadata cluster).
    let message_count = i64::try_from(session.messages().len()).map_err(|_| {
        StoreError::Internal(format!(
            "session '{session_id}' message_count {} exceeds durable i64 range",
            session.messages().len()
        ))
    })?;
    let total_tokens = i64::try_from(session.total_tokens()).map_err(|_| {
        StoreError::Internal(format!(
            "session '{session_id}' total_tokens {} exceeds durable i64 range",
            session.total_tokens()
        ))
    })?;
    tx.execute(
        r"
        INSERT INTO sessions (
            session_id,
            created_at_ms,
            updated_at_ms,
            message_count,
            total_tokens,
            metadata_json,
            session_json
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        ON CONFLICT(session_id) DO UPDATE SET
            created_at_ms = excluded.created_at_ms,
            updated_at_ms = excluded.updated_at_ms,
            message_count = excluded.message_count,
            total_tokens = excluded.total_tokens,
            metadata_json = excluded.metadata_json,
            session_json = excluded.session_json
        ",
        params![
            session_id,
            system_time_millis(session.created_at()),
            system_time_millis(session.updated_at()),
            message_count,
            total_tokens,
            metadata_json,
            session_json,
        ],
    )?;
    Ok(())
}

fn load_session_snapshot_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<Option<Session>, StoreError> {
    tx.query_row(
        "SELECT session_json FROM sessions WHERE session_id = ?1",
        params![id.to_string()],
        |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
    )
    .optional()?
    .map(|bytes| Session::from_persisted_bytes(&bytes).map_err(StoreError::Serialization))
    .transpose()
}

// ---------------------------------------------------------------------------
// Incremental (head-canonical) helpers. All run inside an immediate
// transaction on the caller's connection.
// ---------------------------------------------------------------------------

fn now_millis() -> i64 {
    system_time_millis(SystemTime::now())
}

fn head_row_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<Option<(SessionHead, String)>, SessionStoreError> {
    let row = tx
        .query_row(
            "SELECT head_json, cas_token, version FROM session_heads WHERE session_id = ?1",
            params![id.to_string()],
            |row| {
                Ok((
                    row.get::<_, JsonColumnBytes>(0)?.into_bytes(),
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let Some((head_json, cas_token, row_version)) = row else {
        return Ok(None);
    };
    let head: SessionHead =
        serde_json::from_slice(&head_json).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    if i64::from(head.version) != row_version {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    head.restored_session_version()?;
    Ok(Some((head, cas_token)))
}

/// The head-row checks shared by `materialize_head` and `verify_current_head`:
/// the stored head row exists, its persisted CAS token still equals the token
/// recomputed from the stored head (`Corrupted` otherwise), and that token is
/// `expected`'s (`TranscriptRevisionConflict` otherwise). Reads only the
/// compact head row.
fn current_head_row_matching_in_txn(
    tx: &Transaction<'_>,
    expected: &SessionHead,
) -> Result<SessionHead, SessionStoreError> {
    let (current, stored_token) = head_row_in_txn(tx, &expected.id)?
        .ok_or_else(|| SessionStoreError::NotFound(expected.id.clone()))?;
    let current_token = session_head_cas_token(&current)?;
    if current_token != stored_token {
        return Err(SessionStoreError::Corrupted(expected.id.clone()));
    }
    let expected_token = session_head_cas_token(expected)?;
    if expected_token != current_token {
        return Err(SessionStoreError::TranscriptRevisionConflict {
            id: expected.id.clone(),
            expected: expected_token,
            actual: current_token,
        });
    }
    Ok(current)
}

#[derive(Clone, Copy)]
enum HeadMetadataProjectionOwner {
    PhysicalHead,
    RuntimeBoundary,
}

impl HeadMetadataProjectionOwner {
    fn as_str(self) -> &'static str {
        match self {
            Self::PhysicalHead => "physical_head",
            Self::RuntimeBoundary => "runtime_boundary",
        }
    }
}

#[derive(Debug, Clone)]
struct HeadMetadataOwnerRef {
    /// Immutable head token that created `state_id`.
    ///
    /// Transcript-only successors with the same metadata identity deliberately
    /// do not churn this row.
    head_cas_token: String,
    state_id: String,
}

#[derive(Debug, Clone)]
struct HeadMetadataStateRow {
    predecessor_state_id: Option<String>,
    identity: SessionHeadMetadataIdentity,
    transition_id: String,
}

fn metadata_state_id(head_cas_token: &str) -> String {
    format!("head-metadata-state:{head_cas_token}")
}

fn metadata_owner_ref_in_txn(
    tx: &Connection,
    id: &SessionId,
    owner: HeadMetadataProjectionOwner,
) -> Result<Option<HeadMetadataOwnerRef>, SessionStoreError> {
    tx.query_row(
        r"
        SELECT head_cas_token, state_id
        FROM session_head_metadata_refs
        WHERE session_id = ?1 AND owner = ?2
        ",
        params![id.to_string(), owner.as_str()],
        |row| {
            Ok(HeadMetadataOwnerRef {
                head_cas_token: row.get(0)?,
                state_id: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(StoreError::from)
    .map_err(into_session_store_error)
}

fn metadata_state_in_txn(
    tx: &Connection,
    id: &SessionId,
    state_id: &str,
) -> Result<Option<HeadMetadataStateRow>, SessionStoreError> {
    let stored = tx
        .query_row(
            r"
            SELECT predecessor_state_id, identity_json, transition_id
            FROM session_head_metadata_states
            WHERE session_id = ?1 AND state_id = ?2
            ",
            params![id.to_string(), state_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    stored
        .map(|(predecessor_state_id, identity_json, transition_id)| {
            let identity: SessionHeadMetadataIdentity = serde_json::from_slice(&identity_json)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
            if serde_json::to_vec(&identity).map_err(SessionStoreError::from)? != identity_json {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            Ok(HeadMetadataStateRow {
                predecessor_state_id,
                identity,
                transition_id,
            })
        })
        .transpose()
}

fn parse_metadata_cell(
    id: &SessionId,
    key: String,
    key_route: Vec<u8>,
    exact_value_digest: String,
    metadata_json: Vec<u8>,
) -> Result<Arc<SessionHeadMetadataCell>, SessionStoreError> {
    let route: [u8; 32] = key_route
        .try_into()
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let identity = SessionHeadMetadataCellIdentity::new(
        SessionHeadMetadataValueDigest::parse(exact_value_digest)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
    );
    let cell =
        SessionHeadMetadataCell::from_canonical_json(key, identity, Arc::from(metadata_json))
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    if cell.key_route() != &route {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(Arc::new(cell))
}

fn metadata_cell_in_txn(
    tx: &Connection,
    id: &SessionId,
    key: &str,
    exact_value_digest: &str,
) -> Result<Option<Arc<SessionHeadMetadataCell>>, SessionStoreError> {
    let row = tx
        .query_row(
            r"
            SELECT key_route, metadata_json
            FROM session_head_metadata_cells
            WHERE session_id = ?1
              AND metadata_key = ?2
              AND exact_value_digest = ?3
            ",
            params![id.to_string(), key, exact_value_digest],
            |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                ))
            },
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    row.map(|(key_route, metadata_json)| {
        parse_metadata_cell(
            id,
            key.to_string(),
            key_route,
            exact_value_digest.to_string(),
            metadata_json,
        )
    })
    .transpose()
}

fn persist_metadata_cell_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    cell: &SessionHeadMetadataCell,
) -> Result<(), SessionStoreError> {
    // The covering `(session_id, key_route, metadata_key)` index makes both
    // strict key ranges point lookups. Do not use `metadata_key <> ?` here:
    // SQLite can satisfy that only by walking every historical version of the
    // same hot key, turning a collision guard into O(history).
    let lower_collision = tx
        .query_row(
            r"
            SELECT metadata_key
            FROM session_head_metadata_cells
            WHERE session_id = ?1 AND key_route = ?2 AND metadata_key < ?3
            ORDER BY metadata_key DESC
            LIMIT 1
            ",
            params![id.to_string(), cell.key_route().as_slice(), cell.key()],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let upper_collision = tx
        .query_row(
            r"
            SELECT metadata_key
            FROM session_head_metadata_cells
            WHERE session_id = ?1 AND key_route = ?2 AND metadata_key > ?3
            ORDER BY metadata_key ASC
            LIMIT 1
            ",
            params![id.to_string(), cell.key_route().as_slice(), cell.key()],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    if lower_collision.is_some() || upper_collision.is_some() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let inserted = tx
        .execute(
            r"
            INSERT OR IGNORE INTO session_head_metadata_cells (
                session_id, metadata_key, key_route, exact_value_digest,
                metadata_json, created_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ",
            params![
                id.to_string(),
                cell.key(),
                cell.key_route().as_slice(),
                cell.identity().exact_value_digest().as_str(),
                cell.canonical_json(),
                now_millis(),
            ],
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    if inserted == 0 {
        let stored = metadata_cell_in_txn(
            tx,
            id,
            cell.key(),
            cell.identity().exact_value_digest().as_str(),
        )?
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if stored.key_route() != cell.key_route()
            || stored.identity() != cell.identity()
            || stored.canonical_json() != cell.canonical_json()
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
    }
    Ok(())
}

fn current_metadata_cell_digest_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    key: &str,
) -> Result<Option<(Vec<u8>, String)>, SessionStoreError> {
    tx.query_row(
        r"
        SELECT key_route, exact_value_digest
        FROM session_head_metadata_current
        WHERE session_id = ?1 AND metadata_key = ?2
        ",
        params![id.to_string(), key],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(StoreError::from)
    .map_err(into_session_store_error)
}

fn move_metadata_owner_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    owner: HeadMetadataProjectionOwner,
    head_cas_token: &str,
    state_id: &str,
) -> Result<(), SessionStoreError> {
    tx.execute(
        r"
        INSERT INTO session_head_metadata_refs (
            session_id, owner, head_cas_token, state_id
        ) VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(session_id, owner) DO UPDATE SET
            head_cas_token = excluded.head_cas_token,
            state_id = excluded.state_id
        ",
        params![id.to_string(), owner.as_str(), head_cas_token, state_id],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(())
}

fn insert_metadata_state_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    state_id: &str,
    predecessor_state_id: Option<&str>,
    identity: &SessionHeadMetadataIdentity,
    transition_id: &str,
) -> Result<(), SessionStoreError> {
    let identity_json = serde_json::to_vec(identity).map_err(SessionStoreError::from)?;
    tx.execute(
        r"
        INSERT INTO session_head_metadata_states (
            session_id, state_id, predecessor_state_id, identity_json,
            transition_id, created_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
        ",
        params![
            id.to_string(),
            state_id,
            predecessor_state_id,
            identity_json,
            transition_id,
            now_millis(),
        ],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(())
}

fn insert_metadata_lineage_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    transition_id: &str,
    predecessor_head_cas_token: Option<&str>,
    successor_head_cas_token: &str,
    predecessor_state_id: Option<&str>,
    successor_state_id: &str,
) -> Result<(), SessionStoreError> {
    tx.execute(
        r"
        INSERT INTO session_head_metadata_head_lineage (
            session_id, transition_id, predecessor_head_cas_token,
            successor_head_cas_token, predecessor_state_id,
            successor_state_id, created_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        ",
        params![
            id.to_string(),
            transition_id,
            predecessor_head_cas_token,
            successor_head_cas_token,
            predecessor_state_id,
            successor_state_id,
            now_millis(),
        ],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(())
}

fn persist_metadata_state_delta_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    state_id: &str,
    ordinal: usize,
    mutation: &meerkat_core::session::SessionHeadMetadataCellMutation,
) -> Result<(), SessionStoreError> {
    let ordinal = i64::try_from(ordinal).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    tx.execute(
        r"
        INSERT INTO session_head_metadata_state_deltas (
            session_id, state_id, ordinal, metadata_key, key_route,
            predecessor_exact_value_digest, successor_exact_value_digest
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        ",
        params![
            id.to_string(),
            state_id,
            ordinal,
            mutation.key(),
            mutation.key_route().as_slice(),
            mutation
                .predecessor()
                .map(|identity| identity.exact_value_digest().as_str()),
            mutation
                .successor()
                .map(|cell| cell.identity().exact_value_digest().as_str()),
        ],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(())
}

fn apply_metadata_mutation_to_current_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    mutation: &meerkat_core::session::SessionHeadMetadataCellMutation,
) -> Result<(), SessionStoreError> {
    let observed = current_metadata_cell_digest_in_txn(tx, id, mutation.key())?;
    let expected = mutation
        .predecessor()
        .map(|identity| identity.exact_value_digest().as_str());
    match (observed.as_ref(), expected) {
        (None, None) => {}
        (Some((route, digest)), Some(expected))
            if route.as_slice() == mutation.key_route() && digest.as_str() == expected => {}
        _ => return Err(SessionStoreError::Corrupted(id.clone())),
    }
    match mutation.successor() {
        Some(cell) => {
            persist_metadata_cell_in_txn(tx, id, cell)?;
            tx.execute(
                r"
                INSERT INTO session_head_metadata_current (
                    session_id, metadata_key, key_route, exact_value_digest
                ) VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(session_id, metadata_key) DO UPDATE SET
                    key_route = excluded.key_route,
                    exact_value_digest = excluded.exact_value_digest
                ",
                params![
                    id.to_string(),
                    mutation.key(),
                    mutation.key_route().as_slice(),
                    cell.identity().exact_value_digest().as_str(),
                ],
            )
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        }
        None => {
            let deleted = tx
                .execute(
                    r"
                    DELETE FROM session_head_metadata_current
                    WHERE session_id = ?1 AND metadata_key = ?2
                    ",
                    params![id.to_string(), mutation.key()],
                )
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            if deleted != 1 {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
        }
    }
    Ok(())
}

/// Reconcile one authenticated metadata state transition before publishing its
/// compact head row.
///
/// An unchanged identity is a literal metadata-table no-write path: the
/// physical state is point-checked and no cell/state/delta/ref/lineage row is
/// changed. A root or changed identity verifies the prepared sparse-Merkle
/// chain, writes only its changed cells plus compact lineage, and moves the
/// physical owner in this same transaction.
fn reconcile_head_metadata_transition_in_txn(
    tx: &Transaction<'_>,
    predecessor_head: Option<&SessionHead>,
    predecessor_head_token: Option<&str>,
    successor_head: &SessionHead,
    successor_head_token: &str,
) -> Result<(), SessionStoreError> {
    let id = &successor_head.id;
    if session_head_cas_token(successor_head)? != successor_head_token {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let successor_identity = successor_head
        .metadata_identity()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let projection = successor_head
        .metadata_projection()
        .filter(|projection| projection.identity() == successor_identity)
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if projection
        .mutations()
        .iter()
        .any(|mutation| !mutation.verify())
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }

    let predecessor_identity = predecessor_head.and_then(SessionHead::metadata_identity);
    let physical_ref =
        metadata_owner_ref_in_txn(tx, id, HeadMetadataProjectionOwner::PhysicalHead)?;
    let predecessor_state_id = match predecessor_identity {
        Some(identity) => {
            if projection.predecessor_identity() != Some(identity) {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            let owner = physical_ref
                .as_ref()
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            let state = metadata_state_in_txn(tx, id, &owner.state_id)?
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            if &state.identity != identity {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            Some(owner.state_id.clone())
        }
        None => {
            if projection.predecessor_identity().is_some()
                || !projection.is_full_snapshot()
                || physical_ref.is_some()
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            let current_count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM session_head_metadata_current WHERE session_id = ?1",
                    params![id.to_string()],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            if current_count != 0 {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            if projection.mutations().is_empty() {
                if !successor_identity.is_canonical_empty() {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
            } else if projection.mutations().len()
                != usize::try_from(successor_identity.entry_count())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?
                || projection
                    .mutations()
                    .first()
                    .is_none_or(|mutation| !mutation.predecessor_identity().is_canonical_empty())
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            None
        }
    };

    if predecessor_identity == Some(successor_identity) {
        if !projection.mutations().is_empty() || predecessor_state_id.is_none() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        // Literal stable path: no metadata table is written and no metadata
        // value row is read. The ref's token remains the state-creating anchor.
        return Ok(());
    }

    if predecessor_identity.is_some() && projection.mutations().is_empty() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let successor_state_id = metadata_state_id(successor_head_token);
    insert_metadata_state_in_txn(
        tx,
        id,
        &successor_state_id,
        predecessor_state_id.as_deref(),
        successor_identity,
        successor_head_token,
    )?;
    for (ordinal, mutation) in projection.mutations().iter().enumerate() {
        apply_metadata_mutation_to_current_in_txn(tx, id, mutation)?;
        persist_metadata_state_delta_in_txn(tx, id, &successor_state_id, ordinal, mutation)?;
    }
    move_metadata_owner_in_txn(
        tx,
        id,
        HeadMetadataProjectionOwner::PhysicalHead,
        successor_head_token,
        &successor_state_id,
    )?;
    insert_metadata_lineage_in_txn(
        tx,
        id,
        successor_head_token,
        predecessor_head_token,
        successor_head_token,
        predecessor_state_id.as_deref(),
        &successor_state_id,
    )?;
    // Standalone SessionStore users have no RuntimeStore owner-ref move to
    // trigger convergence. Bound them here as soon as the physical state
    // advances. A divergent runtime owner makes this a read-only no-op; its
    // later atomic owner move performs the same prune.
    prune_converged_metadata_history_in_txn(tx, id, None)
}

fn current_metadata_cells_in_txn(
    tx: &Connection,
    id: &SessionId,
) -> Result<BTreeMap<String, Arc<SessionHeadMetadataCell>>, SessionStoreError> {
    let mut statement = tx
        .prepare(
            r"
            SELECT current.metadata_key, current.key_route, cell.key_route,
                   current.exact_value_digest, cell.metadata_json
            FROM session_head_metadata_current AS current
            JOIN session_head_metadata_cells AS cell
              ON cell.session_id = current.session_id
             AND cell.metadata_key = current.metadata_key
             AND cell.exact_value_digest = current.exact_value_digest
            WHERE current.session_id = ?1
            ORDER BY current.metadata_key
            ",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let rows = statement
        .query_map(params![id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, JsonColumnBytes>(4)?.into_bytes(),
            ))
        })
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let mut cells = BTreeMap::new();
    for (key, current_route, cell_route, exact, bytes) in rows {
        if current_route != cell_route {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let cell = parse_metadata_cell(id, key.clone(), current_route, exact, bytes)?;
        if cells.insert(key, cell).is_some() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
    }
    Ok(cells)
}

#[derive(Debug)]
struct StoredMetadataDelta {
    key: String,
    key_route: Vec<u8>,
    predecessor_exact_value_digest: Option<String>,
    successor_exact_value_digest: Option<String>,
}

fn metadata_state_deltas_in_txn(
    tx: &Connection,
    id: &SessionId,
    state_id: &str,
) -> Result<Vec<StoredMetadataDelta>, SessionStoreError> {
    let mut statement = tx
        .prepare(
            r"
            SELECT metadata_key, key_route, predecessor_exact_value_digest,
                   successor_exact_value_digest
            FROM session_head_metadata_state_deltas
            WHERE session_id = ?1 AND state_id = ?2
            ORDER BY ordinal
            ",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    statement
        .query_map(params![id.to_string(), state_id], |row| {
            Ok(StoredMetadataDelta {
                key: row.get(0)?,
                key_route: row.get(1)?,
                predecessor_exact_value_digest: row.get(2)?,
                successor_exact_value_digest: row.get(3)?,
            })
        })
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)
}

fn materialize_standalone_metadata_state_in_txn(
    tx: &Connection,
    id: &SessionId,
    state_id: &str,
) -> Result<BTreeMap<String, Arc<SessionHeadMetadataCell>>, SessionStoreError> {
    let state = metadata_state_in_txn(tx, id, state_id)?
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if state.predecessor_state_id.is_some() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let mut cells = BTreeMap::new();
    for delta in metadata_state_deltas_in_txn(tx, id, state_id)? {
        if delta.predecessor_exact_value_digest.is_some() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let exact = delta
            .successor_exact_value_digest
            .as_deref()
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        let cell = metadata_cell_in_txn(tx, id, &delta.key, exact)?
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if cell.key_route().as_slice() != delta.key_route.as_slice()
            || cells.insert(delta.key, cell).is_some()
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
    }
    Ok(cells)
}

fn metadata_state_for_head_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    head_token: &str,
) -> Result<Option<String>, SessionStoreError> {
    let id = &head.id;
    if let Some(state_id) = tx
        .query_row(
            r"
            SELECT successor_state_id
            FROM session_head_metadata_head_lineage
            WHERE session_id = ?1 AND successor_head_cas_token = ?2
            ",
            params![id.to_string(), head_token],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
    {
        return Ok(Some(state_id));
    }
    if let Some(state_id) = tx
        .query_row(
            r"
            SELECT predecessor_state_id
            FROM session_head_metadata_head_lineage
            WHERE session_id = ?1 AND predecessor_head_cas_token = ?2
            ",
            params![id.to_string(), head_token],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .flatten()
    {
        return Ok(Some(state_id));
    }
    let expected = head
        .metadata_identity()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    for owner in [
        HeadMetadataProjectionOwner::PhysicalHead,
        HeadMetadataProjectionOwner::RuntimeBoundary,
    ] {
        if let Some(reference) = metadata_owner_ref_in_txn(tx, id, owner)?
            && metadata_state_in_txn(tx, id, &reference.state_id)?
                .is_some_and(|state| &state.identity == expected)
        {
            return Ok(Some(reference.state_id));
        }
    }
    Ok(None)
}

fn attach_head_metadata_projection(
    tx: &Connection,
    head: &mut SessionHead,
    owner: HeadMetadataProjectionOwner,
) -> Result<(), SessionStoreError> {
    let Some(expected_identity) = head.metadata_identity().cloned() else {
        return Ok(());
    };
    let reference = metadata_owner_ref_in_txn(tx, &head.id, owner)?
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    // A transcript-only successor deliberately has no metadata lineage row:
    // the exact owner ref remains pinned to the immutable state-creating
    // token. The compact head's authenticated identity below proves that
    // reusing that state is exact without churning metadata WAL.
    let target_state_id = reference.state_id;
    let target_state = metadata_state_in_txn(tx, &head.id, &target_state_id)?
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    if target_state.identity != expected_identity {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }

    let (mut state_id, mut cells) =
        match metadata_owner_ref_in_txn(tx, &head.id, HeadMetadataProjectionOwner::PhysicalHead)? {
            Some(physical) => (
                physical.state_id,
                current_metadata_cells_in_txn(tx, &head.id)?,
            ),
            None => (
                target_state_id.clone(),
                materialize_standalone_metadata_state_in_txn(tx, &head.id, &target_state_id)?,
            ),
        };
    let mut visited = BTreeSet::new();
    while state_id != target_state_id {
        if !visited.insert(state_id.clone()) {
            return Err(SessionStoreError::Corrupted(head.id.clone()));
        }
        let state = metadata_state_in_txn(tx, &head.id, &state_id)?
            .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
        let Some(predecessor_state_id) = state.predecessor_state_id else {
            cells = materialize_standalone_metadata_state_in_txn(tx, &head.id, &target_state_id)?;
            break;
        };
        for delta in metadata_state_deltas_in_txn(tx, &head.id, &state_id)? {
            match delta.predecessor_exact_value_digest.as_deref() {
                Some(exact) => {
                    let cell = metadata_cell_in_txn(tx, &head.id, &delta.key, exact)?
                        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
                    if cell.key_route().as_slice() != delta.key_route.as_slice() {
                        return Err(SessionStoreError::Corrupted(head.id.clone()));
                    }
                    cells.insert(delta.key, cell);
                }
                None => {
                    cells.remove(&delta.key);
                }
            }
        }
        state_id = predecessor_state_id;
    }
    let projection = Arc::new(
        SessionHeadMetadataProjection::from_snapshot(
            expected_identity,
            cells.into_values().collect(),
        )
        .map_err(|_| SessionStoreError::Corrupted(head.id.clone()))?,
    );
    head.attach_metadata_projection(projection)
}

fn persist_standalone_metadata_snapshot_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    head_token: &str,
) -> Result<String, SessionStoreError> {
    let id = &head.id;
    let identity = head
        .metadata_identity()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let projection = head
        .metadata_projection()
        .filter(|projection| {
            projection.identity() == identity
                && projection.predecessor_identity().is_none()
                && projection.is_full_snapshot()
        })
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if projection
        .mutations()
        .iter()
        .any(|mutation| !mutation.verify())
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    if projection.mutations().is_empty() {
        if !identity.is_canonical_empty() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
    } else if projection.mutations().len()
        != usize::try_from(identity.entry_count())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?
        || projection
            .mutations()
            .first()
            .is_none_or(|mutation| !mutation.predecessor_identity().is_canonical_empty())
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let state_id = metadata_state_id(head_token);
    if let Some(stored) = metadata_state_in_txn(tx, id, &state_id)? {
        if stored.identity != *identity
            || stored.predecessor_state_id.is_some()
            || stored.transition_id != head_token
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let stored_deltas = metadata_state_deltas_in_txn(tx, id, &state_id)?;
        if stored_deltas.len() != projection.mutations().len() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        for (delta, mutation) in stored_deltas.iter().zip(projection.mutations()) {
            let cell = mutation
                .successor()
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            if !mutation.verify()
                || mutation.predecessor().is_some()
                || delta.key != mutation.key()
                || delta.key_route.as_slice() != mutation.key_route()
                || delta.predecessor_exact_value_digest.is_some()
                || delta.successor_exact_value_digest.as_deref()
                    != Some(cell.identity().exact_value_digest().as_str())
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            let stored_cell = metadata_cell_in_txn(
                tx,
                id,
                mutation.key(),
                cell.identity().exact_value_digest().as_str(),
            )?
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            if stored_cell.identity() != cell.identity()
                || stored_cell.key_route() != cell.key_route()
                || stored_cell.canonical_json() != cell.canonical_json()
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
        }
        let lineage = tx
            .query_row(
                r"
                SELECT transition_id, predecessor_head_cas_token,
                       predecessor_state_id, successor_state_id
                FROM session_head_metadata_head_lineage
                WHERE session_id = ?1 AND successor_head_cas_token = ?2
                ",
                params![id.to_string(), head_token],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if lineage.0 != head_token
            || lineage.1.is_some()
            || lineage.2.is_some()
            || lineage.3 != state_id
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        return Ok(state_id);
    }
    insert_metadata_state_in_txn(tx, id, &state_id, None, identity, head_token)?;
    for (ordinal, mutation) in projection.mutations().iter().enumerate() {
        if mutation.predecessor().is_some() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let cell = mutation
            .successor()
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        persist_metadata_cell_in_txn(tx, id, cell)?;
        persist_metadata_state_delta_in_txn(tx, id, &state_id, ordinal, mutation)?;
    }
    insert_metadata_lineage_in_txn(tx, id, head_token, None, head_token, None, &state_id)?;
    Ok(state_id)
}

fn delete_unreferenced_metadata_cell_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    key: &str,
    exact_value_digest: &str,
) -> Result<(), SessionStoreError> {
    tx.execute(
        r"
        DELETE FROM session_head_metadata_cells
        WHERE session_id = ?1
          AND metadata_key = ?2
          AND exact_value_digest = ?3
          AND NOT EXISTS (
              SELECT 1 FROM session_head_metadata_current AS current
              WHERE current.session_id = ?1
                AND current.metadata_key = ?2
                AND current.exact_value_digest = ?3
          )
          AND NOT EXISTS (
              SELECT 1 FROM session_head_metadata_state_deltas AS delta
              WHERE delta.session_id = ?1
                AND delta.metadata_key = ?2
                AND (
                    delta.predecessor_exact_value_digest = ?3
                    OR delta.successor_exact_value_digest = ?3
                )
          )
        ",
        params![id.to_string(), key, exact_value_digest],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(())
}

/// Bound retained metadata history after RuntimeStore and the physical head
/// converge on the same exact state.
///
/// Keep the current state plus its direct predecessor/delta as the latest
/// exact-retry witness. Rebase that predecessor to a root, remove its now-false
/// historical lineage plus every older state/delta/lineage row, then
/// point-delete cell versions no longer named by current state or the retained
/// witness. Work is proportional to the since-boundary metadata chain, never
/// to the accumulated session lifetime.
fn prune_converged_metadata_history_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    retired_runtime_state: Option<&str>,
) -> Result<(), SessionStoreError> {
    let physical = metadata_owner_ref_in_txn(tx, id, HeadMetadataProjectionOwner::PhysicalHead)?
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let runtime = metadata_owner_ref_in_txn(tx, id, HeadMetadataProjectionOwner::RuntimeBoundary)?;
    if runtime
        .as_ref()
        .is_some_and(|runtime| runtime.state_id != physical.state_id)
    {
        return Ok(());
    }

    let physical_state = metadata_state_in_txn(tx, id, &physical.state_id)?
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let retained_predecessor = physical_state.predecessor_state_id;
    let mut delete_states = Vec::new();
    let mut candidates = BTreeSet::new();
    let mut cursor = match retained_predecessor.as_deref() {
        Some(state_id) => {
            metadata_state_in_txn(tx, id, state_id)?
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?
                .predecessor_state_id
        }
        None => None,
    };
    let mut visited = BTreeSet::new();
    while let Some(state_id) = cursor {
        if !visited.insert(state_id.clone()) {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let state = metadata_state_in_txn(tx, id, &state_id)?
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        for delta in metadata_state_deltas_in_txn(tx, id, &state_id)? {
            if let Some(digest) = delta.predecessor_exact_value_digest {
                candidates.insert((delta.key.clone(), digest));
            }
            if let Some(digest) = delta.successor_exact_value_digest {
                candidates.insert((delta.key, digest));
            }
        }
        cursor = state.predecessor_state_id.clone();
        delete_states.push(state_id);
    }
    if let Some(state_id) = retired_runtime_state
        && state_id != physical.state_id
        && retained_predecessor.as_deref() != Some(state_id)
        && !delete_states.iter().any(|existing| existing == state_id)
    {
        let state = metadata_state_in_txn(tx, id, state_id)?
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if state.predecessor_state_id.is_some() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        for delta in metadata_state_deltas_in_txn(tx, id, state_id)? {
            if let Some(digest) = delta.predecessor_exact_value_digest {
                candidates.insert((delta.key.clone(), digest));
            }
            if let Some(digest) = delta.successor_exact_value_digest {
                candidates.insert((delta.key, digest));
            }
        }
        delete_states.push(state_id.to_string());
    }

    if let Some(predecessor_state_id) = retained_predecessor.as_deref() {
        for delta in metadata_state_deltas_in_txn(tx, id, predecessor_state_id)? {
            if let Some(digest) = delta.predecessor_exact_value_digest {
                candidates.insert((delta.key.clone(), digest));
            }
            if let Some(digest) = delta.successor_exact_value_digest {
                candidates.insert((delta.key, digest));
            }
        }
        tx.execute(
            r"
            DELETE FROM session_head_metadata_state_deltas
            WHERE session_id = ?1 AND state_id = ?2
            ",
            params![id.to_string(), predecessor_state_id],
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
        tx.execute(
            r"
            UPDATE session_head_metadata_states
            SET predecessor_state_id = NULL
            WHERE session_id = ?1 AND state_id = ?2
            ",
            params![id.to_string(), predecessor_state_id],
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
        tx.execute(
            r"
            DELETE FROM session_head_metadata_head_lineage
            WHERE session_id = ?1 AND successor_state_id = ?2
            ",
            params![id.to_string(), predecessor_state_id],
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    }
    for state_id in &delete_states {
        tx.execute(
            r"
            DELETE FROM session_head_metadata_state_deltas
            WHERE session_id = ?1 AND state_id = ?2
            ",
            params![id.to_string(), state_id],
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
        tx.execute(
            r"
            DELETE FROM session_head_metadata_head_lineage
            WHERE session_id = ?1 AND successor_state_id = ?2
            ",
            params![id.to_string(), state_id],
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
        tx.execute(
            r"
            DELETE FROM session_head_metadata_states
            WHERE session_id = ?1 AND state_id = ?2
            ",
            params![id.to_string(), state_id],
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    }
    for (key, digest) in candidates {
        delete_unreferenced_metadata_cell_in_txn(tx, id, &key, &digest)?;
    }
    Ok(())
}

/// Move the retained RuntimeStore boundary reference to `head`.
///
/// The runtime authority row and this reference update share one transaction.
/// Ordinary equal-state boundaries are a literal no-write path. Co-tenant
/// stores prune converged physical/runtime metadata history. An externally
/// paired RuntimeStore instead retains only its store-verified runtime snapshot
/// and must not require or invent a local physical-owner reference.
#[doc(hidden)]
pub fn retain_runtime_boundary_head_metadata_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<(), SessionStoreError> {
    let Some(identity) = head.metadata_identity() else {
        return Ok(());
    };
    let head_token = session_head_cas_token(head)?;
    let current =
        metadata_owner_ref_in_txn(tx, &head.id, HeadMetadataProjectionOwner::RuntimeBoundary)?;
    let mut state_id = metadata_state_for_head_in_txn(tx, head, &head_token)?;
    if state_id.is_none() {
        state_id = Some(persist_standalone_metadata_snapshot_in_txn(
            tx,
            head,
            &head_token,
        )?);
    }
    let state_id = state_id.ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    let state = metadata_state_in_txn(tx, &head.id, &state_id)?
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    if &state.identity != identity {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }
    if current
        .as_ref()
        .is_some_and(|current| current.state_id == state_id)
    {
        return Ok(());
    }
    let retired_runtime_state = current.as_ref().map(|current| current.state_id.as_str());
    move_metadata_owner_in_txn(
        tx,
        &head.id,
        HeadMetadataProjectionOwner::RuntimeBoundary,
        &head_token,
        &state_id,
    )?;
    if metadata_owner_ref_in_txn(tx, &head.id, HeadMetadataProjectionOwner::PhysicalHead)?.is_none()
    {
        return Ok(());
    }
    prune_converged_metadata_history_in_txn(tx, &head.id, retired_runtime_state)
}

/// Clear the retained runtime-boundary reference before deleting its
/// co-tenant authority row and prune history no longer needed by any owner.
#[doc(hidden)]
pub fn clear_runtime_boundary_head_metadata_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<(), SessionStoreError> {
    let retired = metadata_owner_ref_in_txn(tx, id, HeadMetadataProjectionOwner::RuntimeBoundary)?;
    tx.execute(
        "DELETE FROM session_head_metadata_refs WHERE session_id = ?1 AND owner = 'runtime_boundary'",
        params![id.to_string()],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    prune_converged_metadata_history_in_txn(
        tx,
        id,
        retired.as_ref().map(|retired| retired.state_id.as_str()),
    )
}

/// Write the head row and restore the row-materialization rule.
///
/// A strand-changing head write point-settles only the strand it just left as
/// a splice delta of the new head. Same-strand appends do no topology work;
/// whole-history reachability and orphan collection are explicit maintenance
/// concerns.
fn write_head_row_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<String, SessionStoreError> {
    if head.metadata_identity().is_some() {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: head.id.clone(),
            reason: "authenticated HeadCanonical metadata may only advance through a sealed \
                     prepared mutation"
                .to_string(),
        });
    }
    let previous_strand = head_row_in_txn(tx, &head.id)?.map(|(stored, _)| stored.strand);
    let cas_token = write_head_row_only_in_txn(tx, head)?;
    settle_strand_topology_in_txn(tx, head, previous_strand.as_ref())?;
    Ok(cas_token)
}

fn write_head_row_only_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<String, SessionStoreError> {
    head.require_current_envelope_for_write()?;
    let cas_token = session_head_cas_token(head)?;
    // `SessionHead` skips the Arc carrier: runtime authority and ordinary CAS
    // rows remain bounded regardless of accumulated user/config metadata.
    let head_json = serde_json::to_vec(head).map_err(SessionStoreError::from)?;
    let metadata_json = serde_json::to_string(&head.metadata).map_err(SessionStoreError::from)?;
    let message_count = i64::try_from(head.message_count).map_err(|_| {
        SessionStoreError::Internal(format!(
            "session '{}' head message_count {} exceeds durable i64 range",
            head.id, head.message_count
        ))
    })?;
    let rewrite_count = i64::try_from(head.rewrite_count).map_err(|_| {
        SessionStoreError::Internal(format!(
            "session '{}' head rewrite_count {} exceeds durable i64 range",
            head.id, head.rewrite_count
        ))
    })?;
    let total_tokens = i64::try_from(head.usage.total_tokens()).map_err(|_| {
        SessionStoreError::Internal(format!(
            "session '{}' head total_tokens {} exceeds durable i64 range",
            head.id,
            head.usage.total_tokens()
        ))
    })?;
    tx.execute(
        r"
        INSERT INTO session_heads (
            session_id, version, strand, head_revision, message_count,
            rewrite_count, total_tokens, created_at_ms, updated_at_ms,
            metadata_json, head_json, cas_token
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
        ON CONFLICT(session_id) DO UPDATE SET
            version = excluded.version,
            strand = excluded.strand,
            head_revision = excluded.head_revision,
            message_count = excluded.message_count,
            rewrite_count = excluded.rewrite_count,
            total_tokens = excluded.total_tokens,
            created_at_ms = excluded.created_at_ms,
            updated_at_ms = excluded.updated_at_ms,
            metadata_json = excluded.metadata_json,
            head_json = excluded.head_json,
            cas_token = excluded.cas_token
        ",
        params![
            head.id.to_string(),
            i64::from(head.version),
            head.strand.as_str(),
            head.head_revision,
            message_count,
            rewrite_count,
            total_tokens,
            system_time_millis(head.created_at),
            system_time_millis(head.updated_at),
            metadata_json,
            head_json,
            cas_token,
        ],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(cas_token)
}

/// Rows a strand physically owns. For a materialized strand this is its
/// logical length; for a superseded one it is only the splice span, so read
/// paths must use [`strand_logical_len_in_txn`] instead.
fn materialized_row_count_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
) -> Result<u64, SessionStoreError> {
    let count: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM session_strand_messages WHERE session_id = ?1 AND strand = ?2",
            params![id.to_string(), strand.as_str()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    u64::try_from(count).map_err(|_| SessionStoreError::Corrupted(id.clone()))
}

/// Whether an exact strand key owns any physical row.
///
/// Prepared rewrite occurrence ids must be empty before their immutable link
/// is installed. A LIMIT-1 probe keeps that conflict check independent of the
/// number of stray/corrupt rows at the key.
fn strand_has_physical_rows_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
) -> Result<bool, SessionStoreError> {
    tx.query_row(
        "SELECT 1 FROM session_strand_messages
         WHERE session_id = ?1 AND strand = ?2
         LIMIT 1",
        params![id.to_string(), strand.as_str()],
        |_row| Ok(()),
    )
    .optional()
    .map(|row| row.is_some())
    .map_err(StoreError::from)
    .map_err(into_session_store_error)
}

/// One past the highest physical row sequence on a strand.
///
/// Linked rewrite strands are sparse: they own the replacement span inside
/// the link's base length and may later own an ordinary appended tail beyond
/// that base. `COUNT(*)` cannot describe that logical extent.
fn physical_row_extent_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
) -> Result<u64, SessionStoreError> {
    let max_seq: Option<i64> = tx
        .query_row(
            "SELECT MAX(seq) FROM session_strand_messages WHERE session_id = ?1 AND strand = ?2",
            params![id.to_string(), strand.as_str()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    match max_seq {
        Some(seq) => u64::try_from(seq)
            .ok()
            .and_then(|seq| seq.checked_add(1))
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone())),
        None => Ok(0),
    }
}

// ---------------------------------------------------------------------------
// Bounded active overlays and periodically settled materialized anchors.
// ---------------------------------------------------------------------------

/// One persisted supersession edge.
#[derive(Debug, Clone)]
struct StrandLinkRow {
    successor: TranscriptStrandId,
    splice: StrandSplice,
}

/// Supersession edges keyed by superseded strand.
///
/// Ordinary materialization populates this map only from bounded point reads
/// reachable from the store-issued anchor/head. Explicit audit and maintenance
/// may still load the complete historical map.
type StrandLinks = std::collections::HashMap<String, StrandLinkRow>;

/// Point-read one immutable strand descriptor.
///
/// Ordinary prepared rewrites name every descriptor they may create or
/// observe. The hot apply/retry path must therefore read those exact keys
/// instead of loading and validating the session's accumulated topology.
/// Full topology validation remains part of explicit activation, rewrite
/// audit, and doctor/maintenance surfaces.
fn strand_link_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
) -> Result<Option<StrandLinkRow>, SessionStoreError> {
    let row = tx
        .query_row(
            "SELECT successor, strand_len, splice_start, splice_end, successor_end
             FROM session_strand_links
             WHERE session_id = ?1 AND strand = ?2",
            params![id.to_string(), strand.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let Some((successor, strand_len, splice_start, splice_end, successor_end)) = row else {
        return Ok(None);
    };
    let corrupt = || SessionStoreError::Corrupted(id.clone());
    let splice = StrandSplice {
        strand_len: u64::try_from(strand_len).map_err(|_| corrupt())?,
        splice_start: u64::try_from(splice_start).map_err(|_| corrupt())?,
        splice_end: u64::try_from(splice_end).map_err(|_| corrupt())?,
        successor_end: u64::try_from(successor_end).map_err(|_| corrupt())?,
    };
    if !splice.is_well_formed() {
        return Err(corrupt());
    }
    Ok(Some(StrandLinkRow {
        successor: TranscriptStrandId::from_persisted(successor),
        splice,
    }))
}

/// Load only topology reachable from the named roots, refusing any path whose
/// active depth exceeds the store-issued budget.
///
/// This is the ordinary read primitive. Historical links not reachable from
/// the current anchor/head are deliberately invisible here; whole-graph
/// validation remains an explicit audit/maintenance operation.
fn bounded_strand_links_for_roots_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    roots: &[TranscriptStrandId],
    max_hops_per_root: usize,
) -> Result<StrandLinks, SessionStoreError> {
    let mut links = StrandLinks::new();
    let mut verified_to_terminal = std::collections::HashSet::new();
    for root in roots {
        let mut cursor = root.clone();
        let mut path = std::collections::HashSet::new();
        let mut hops = 0_usize;
        loop {
            if verified_to_terminal.contains(cursor.as_str()) {
                break;
            }
            if !path.insert(cursor.as_str().to_string()) {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            let link = match links.get(cursor.as_str()) {
                Some(link) => Some(link.clone()),
                None => strand_link_in_txn(tx, id, &cursor)?,
            };
            let Some(link) = link else {
                break;
            };
            if hops == max_hops_per_root {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            hops = hops
                .checked_add(1)
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            let successor = link.successor.clone();
            if let Some(existing) = links.insert(cursor.as_str().to_string(), link)
                && existing.successor != successor
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            cursor = successor;
        }
        verified_to_terminal.extend(path);
    }
    Ok(links)
}

fn ordinary_topology_hop_budget(
    head: &SessionHead,
    additional_rewrites: usize,
) -> Result<usize, SessionStoreError> {
    let anchor = head
        .row_lineage_anchor
        .as_ref()
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    let post_anchor = head
        .rewrite_count
        .checked_sub(anchor.rewrite_count())
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    usize::try_from(post_anchor)
        .ok()
        .and_then(|post_anchor| {
            usize::try_from(SESSION_ROW_LINEAGE_REBASE_INTERVAL)
                .ok()
                .and_then(|interval| interval.checked_add(post_anchor))
        })
        .and_then(|budget| budget.checked_add(additional_rewrites))
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))
}

fn reconcile_exact_strand_link_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    successor: &TranscriptStrandId,
    splice: StrandSplice,
) -> Result<(), SessionStoreError> {
    if strand == successor || !splice.is_well_formed() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    if let Some(existing) = strand_link_in_txn(tx, id, strand)? {
        if existing.successor == *successor && existing.splice == splice {
            return Ok(());
        }
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    if strand_has_physical_rows_in_txn(tx, id, strand)? {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    tx.execute(
        "INSERT INTO session_strand_links
             (session_id, strand, successor, strand_len, splice_start, splice_end,
              successor_end, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id.to_string(),
            strand.as_str(),
            successor.as_str(),
            i64::try_from(splice.strand_len)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            i64::try_from(splice.splice_start)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            i64::try_from(splice.splice_end)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            i64::try_from(splice.successor_end)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            now_millis(),
        ],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(())
}

/// Validate the session's functional strand graph once and return every
/// strand named as an edge target.
///
/// Specialized multi-rewrite catch-up carries this result across all pending
/// occurrences. Reloading or re-walking the full retained graph for each
/// occurrence would turn a `k`-rewrite recovery into O(k²) topology work.
fn validate_strand_links_acyclic(
    id: &SessionId,
    links: &StrandLinks,
) -> Result<std::collections::HashSet<String>, SessionStoreError> {
    let linked_successors = links
        .values()
        .map(|link| link.successor.as_str().to_string())
        .collect::<std::collections::HashSet<_>>();
    let mut settled = std::collections::HashSet::with_capacity(links.len());
    for start in links.keys() {
        if settled.contains(start) {
            continue;
        }
        let mut path = std::collections::HashSet::new();
        let mut cursor = start.as_str();
        while let Some(link) = links.get(cursor) {
            if settled.contains(cursor) {
                break;
            }
            if !path.insert(cursor.to_string()) {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            cursor = link.successor.as_str();
        }
        settled.extend(path);
    }
    Ok(linked_successors)
}

fn strand_links_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<StrandLinks, SessionStoreError> {
    let mut stmt = tx
        .prepare(
            "SELECT strand, successor, strand_len, splice_start, splice_end, successor_end
             FROM session_strand_links WHERE session_id = ?1",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let rows = stmt
        .query_map(params![id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let mut links = StrandLinks::with_capacity(rows.len());
    for (strand, successor, strand_len, splice_start, splice_end, successor_end) in rows {
        let corrupt = || SessionStoreError::Corrupted(id.clone());
        let splice = StrandSplice {
            strand_len: u64::try_from(strand_len).map_err(|_| corrupt())?,
            splice_start: u64::try_from(splice_start).map_err(|_| corrupt())?,
            splice_end: u64::try_from(splice_end).map_err(|_| corrupt())?,
            successor_end: u64::try_from(successor_end).map_err(|_| corrupt())?,
        };
        // A malformed durable descriptor could silently serve the wrong
        // rows; refuse it instead (terminal-truth store-metadata cluster).
        if !splice.is_well_formed() {
            return Err(corrupt());
        }
        links.insert(
            strand,
            StrandLinkRow {
                successor: TranscriptStrandId::from_persisted(successor),
                splice,
            },
        );
    }
    Ok(links)
}

/// Logical row count of a strand: the link's recorded length for a
/// superseded strand, the physical count for a materialized one.
fn strand_logical_len_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    links: &StrandLinks,
) -> Result<u64, SessionStoreError> {
    match links.get(strand.as_str()) {
        Some(link) => Ok(link
            .splice
            .strand_len
            .max(physical_row_extent_in_txn(tx, id, strand)?)),
        None => materialized_row_count_in_txn(tx, id, strand),
    }
}

/// Serve a strand's logical rows, following supersession edges for the runs
/// the strand no longer owns.
fn resolve_strand_bytes_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    range: std::ops::Range<u64>,
    links: &StrandLinks,
) -> Result<Vec<Vec<u8>>, SessionStoreError> {
    // A chain cannot legally revisit a strand, so the edge count bounds the
    // hops; exceeding it means the durable edges cycle.
    resolve_strand_bytes_hops(tx, id, strand, range, links, links.len())
}

fn resolve_strand_bytes_hops(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    range: std::ops::Range<u64>,
    links: &StrandLinks,
    hops: usize,
) -> Result<Vec<Vec<u8>>, SessionStoreError> {
    let Some(link) = links.get(strand.as_str()) else {
        return strand_row_bytes_in_txn(tx, id, strand, range);
    };
    let logical_len = link
        .splice
        .strand_len
        .max(physical_row_extent_in_txn(tx, id, strand)?);
    if hops == 0 || range.start > range.end || range.end > logical_len {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let wanted = usize::try_from(range.end - range.start)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let mut rows = Vec::with_capacity(wanted);
    let linked_end = range.end.min(link.splice.strand_len);
    if range.start < linked_end {
        for segment in link.splice.segments(range.start..linked_end) {
            match segment {
                StrandSegment::Retained(span) => {
                    rows.extend(strand_row_bytes_in_txn(tx, id, strand, span)?);
                }
                StrandSegment::Successor(span) => {
                    rows.extend(resolve_strand_bytes_hops(
                        tx,
                        id,
                        &link.successor,
                        span,
                        links,
                        hops - 1,
                    )?);
                }
            }
        }
    }
    let tail_start = range.start.max(link.splice.strand_len);
    if tail_start < range.end {
        rows.extend(strand_row_bytes_in_txn(
            tx,
            id,
            strand,
            tail_start..range.end,
        )?);
    }
    if rows.len() != wanted {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(rows)
}

/// Settle one bounded active overlay into exact direct rows.
///
/// The caller must derive `links` either from a store-issued head/anchor
/// budget or from an explicit one-time migration audit. The full logical bytes
/// are resolved before the edge is retired, missing direct rows are reconciled
/// byte-for-byte, and the resulting strand is then a singular O(document)
/// cold-read authority. Historical inbound links remain valid because the
/// strand id and bytes do not change.
fn settle_resolved_strand_direct_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    logical_len: u64,
    links: &StrandLinks,
) -> Result<Vec<Vec<u8>>, SessionStoreError> {
    let serialized_rows = resolve_strand_bytes_in_txn(tx, id, strand, 0..logical_len, links)?;
    if physical_row_extent_in_txn(tx, id, strand)? > logical_len {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    reconcile_serialized_strand_rows_in_txn(tx, id, strand, 0, &serialized_rows)?;
    if links.contains_key(strand.as_str()) {
        let removed = tx
            .execute(
                "DELETE FROM session_strand_links WHERE session_id = ?1 AND strand = ?2",
                params![id.to_string(), strand.as_str()],
            )
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        if removed != 1 {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
    }
    if materialized_row_count_in_txn(tx, id, strand)? != logical_len
        || physical_row_extent_in_txn(tx, id, strand)? != logical_len
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(serialized_rows)
}

/// Re-encode `strand` as the splice delta of `successor`, deleting the rows
/// the successor reproduces byte-for-byte.
///
/// The splice is derived by comparing the two persisted row vectors, so the
/// edge can never claim sharing that does not exist; a splice that shares
/// nothing (a full-transcript compaction) records the edge and keeps every
/// row. The refusals — already superseded, empty, self, or an edge that
/// would close a cycle — leave the strand materialized: correctness never
/// depends on supersession having run, only durable size does.
fn supersede_strand_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    successor: &TranscriptStrandId,
) -> Result<(), SessionStoreError> {
    if strand == successor {
        return Ok(());
    }
    if strand_link_in_txn(tx, id, strand)?.is_some() {
        return Ok(());
    }
    let hop_budget = usize::try_from(SESSION_ROW_LINEAGE_REBASE_INTERVAL)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let links =
        bounded_strand_links_for_roots_in_txn(tx, id, std::slice::from_ref(successor), hop_budget)?;
    // Refuse an edge whose successor already resolves back through `strand`:
    // a cycle would make both strands unreadable.
    let mut cursor: &str = successor.as_str();
    for _ in 0..=links.len() {
        if cursor == strand.as_str() {
            return Ok(());
        }
        let Some(next) = links.get(cursor) else {
            break;
        };
        cursor = next.successor.as_str();
    }

    let strand_len = materialized_row_count_in_txn(tx, id, strand)?;
    if strand_len == 0 {
        return Ok(());
    }
    let strand_rows = strand_row_bytes_in_txn(tx, id, strand, 0..strand_len)?;
    let successor_len = strand_logical_len_in_txn(tx, id, successor, &links)?;
    let successor_rows = resolve_strand_bytes_in_txn(tx, id, successor, 0..successor_len, &links)?;
    let splice = StrandSplice::between(&strand_rows, &successor_rows);
    // The edge is recorded even when nothing is shared (a full-transcript
    // compaction retains its whole parent by definition): the link is what
    // makes supersession idempotent, so later writes never recompute an
    // O(transcript) comparison that already settled.
    let to_i64 =
        |value: u64| i64::try_from(value).map_err(|_| SessionStoreError::Corrupted(id.clone()));
    let durable_strand_len = to_i64(splice.strand_len)?;
    let durable_splice_start = to_i64(splice.splice_start)?;
    let durable_splice_end = to_i64(splice.splice_end)?;
    let durable_successor_end = to_i64(splice.successor_end)?;
    tx.execute(
        "INSERT OR REPLACE INTO session_strand_links
             (session_id, strand, successor, strand_len, splice_start, splice_end,
              successor_end, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id.to_string(),
            strand.as_str(),
            successor.as_str(),
            durable_strand_len,
            durable_splice_start,
            durable_splice_end,
            durable_successor_end,
            now_millis(),
        ],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    tx.execute(
        "DELETE FROM session_strand_messages
         WHERE session_id = ?1 AND strand = ?2 AND (seq < ?3 OR seq >= ?4)",
        params![
            id.to_string(),
            strand.as_str(),
            durable_splice_start,
            durable_splice_end,
        ],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(())
}

/// Settle only the strand transition named by an ordinary head write.
///
/// Whole-history reachability and orphan collection are maintenance concerns;
/// neither belongs on the append/save path.
fn settle_strand_topology_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    previous_strand: Option<&TranscriptStrandId>,
) -> Result<(), SessionStoreError> {
    let id = &head.id;
    if let Some(previous) = previous_strand
        && previous != &head.strand
    {
        // The head transition names the only newly inactive strand. Point
        // settle that exact edge; historical reachability collection belongs
        // to explicit maintenance and must not tax an ordinary head write.
        if head.rewrite_count == 0 {
            // With no rewrite rows, no historical authority can name the old
            // strand. Delete that exact key instead of retaining a useless
            // overlay edge or scanning an empty-history reachability graph.
            for sql in [
                "DELETE FROM session_strand_messages WHERE session_id = ?1 AND strand = ?2",
                "DELETE FROM session_strand_links WHERE session_id = ?1 AND strand = ?2",
            ] {
                tx.execute(sql, params![id.to_string(), previous.as_str()])
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
            }
        } else {
            supersede_strand_in_txn(tx, id, previous, &head.strand)?;
        }
    }
    Ok(())
}

/// Test support: what the reads and verifications of one thread fetched
/// since the last [`read_tally::take`]. A transaction's body runs on one
/// thread, so a test empties the tally inside its transaction and reads it
/// there.
#[cfg(test)]
mod read_tally {
    use std::cell::Cell;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(super) struct ReadTally {
        /// Rows of `session_rewrites` fetched with their documents.
        pub(super) rewrite_documents: u64,
        /// Rows of `session_strand_messages` fetched.
        pub(super) strand_rows: u64,
        /// Tail rows whose extension the graph proved for lineage replay.
        pub(super) verified_tail_rows: u64,
        /// Head verifications run.
        pub(super) verifications: u64,
    }

    thread_local! {
        static TALLY: Cell<ReadTally> = const {
            Cell::new(ReadTally {
                rewrite_documents: 0,
                strand_rows: 0,
                verified_tail_rows: 0,
                verifications: 0,
            })
        };
    }

    pub(super) fn add(update: impl FnOnce(&mut ReadTally)) {
        TALLY.with(|tally| {
            let mut current = tally.get();
            update(&mut current);
            tally.set(current);
        });
    }

    /// The tally so far, which starts again from zero.
    pub(super) fn take() -> ReadTally {
        TALLY.with(Cell::take)
    }
}

fn strand_row_bytes_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    range: std::ops::Range<u64>,
) -> Result<Vec<Vec<u8>>, SessionStoreError> {
    query_strand_rows_in_txn(tx, id, strand, range, |row| {
        Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes())
    })
}

fn query_strand_rows_in_txn<T>(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    range: std::ops::Range<u64>,
    read: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, SessionStoreError> {
    if range.start >= range.end {
        return Ok(Vec::new());
    }
    let start = i64::try_from(range.start).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let end = i64::try_from(range.end).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let mut stmt = tx
        .prepare(
            "SELECT message_json FROM session_strand_messages
             WHERE session_id = ?1 AND strand = ?2 AND seq >= ?3 AND seq < ?4
             ORDER BY seq ASC",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let rows = stmt
        .query_map(params![id.to_string(), strand.as_str(), start, end], read)
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    #[cfg(test)]
    read_tally::add(|tally| tally.strand_rows += rows.len() as u64);
    let expected = range.end - range.start;
    if rows.len() as u64 != expected {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(rows)
}

/// A strand's logical messages, following exact overlay edges. Every read path
/// goes through here: a linked strand owns only its splice span and direct
/// append tail.
fn strand_messages_with_bounded_topology_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    range: std::ops::Range<u64>,
    (head, stored_token): (SessionHead, String),
) -> Result<(Vec<Message>, usize), SessionStoreError> {
    if session_head_cas_token(&head)? != stored_token {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let hop_budget = ordinary_topology_hop_budget(&head, 0)?;
    let links =
        bounded_strand_links_for_roots_in_txn(tx, id, std::slice::from_ref(strand), hop_budget)?;
    let loaded_link_rows = links.len();
    let messages = strand_messages_with_links_in_txn(tx, id, strand, range, &links)?;
    Ok((messages, loaded_link_rows))
}

fn strand_messages_with_links_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    range: std::ops::Range<u64>,
    links: &StrandLinks,
) -> Result<Vec<Message>, SessionStoreError> {
    if !links.contains_key(strand.as_str()) {
        // A direct range already arrives in logical order. Decode from the
        // SQLite row without staging a second copy of the entire tail.
        // Keep stepping after a JSON failure so a later SQLite conversion
        // error still takes precedence, as it does for a linked range.
        let mut corrupted = false;
        let rows = query_strand_rows_in_txn(tx, id, strand, range, |row| {
            let value = row.get_ref(0)?;
            let fallback;
            let bytes = match value.as_bytes() {
                Ok(bytes) => bytes,
                Err(_) => {
                    fallback = row.get::<_, JsonColumnBytes>(0)?.into_bytes();
                    &fallback
                }
            };
            if corrupted {
                return Ok(None);
            }
            let message = serde_json::from_slice::<Message>(bytes).ok();
            corrupted = message.is_none();
            Ok(message)
        })?;
        return rows
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()));
    }
    resolve_strand_bytes_in_txn(tx, id, strand, range, links)?
        .into_iter()
        .map(|bytes| {
            serde_json::from_slice::<Message>(&bytes)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))
        })
        .collect()
}

/// Append rows with the trait's contiguity/idempotency contract: base_seq
/// must not exceed the current row count; overlapping rows must be
/// byte-identical; shrink is structurally inexpressible.
fn insert_strand_rows_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    base_seq: u64,
    messages: &[Message],
) -> Result<(), SessionStoreError> {
    let hop_budget = usize::try_from(SESSION_ROW_LINEAGE_REBASE_INTERVAL)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let links =
        bounded_strand_links_for_roots_in_txn(tx, id, std::slice::from_ref(strand), hop_budget)?;
    if let Some(link) = links.get(strand.as_str()) {
        // A superseded strand is history: its rows live as a splice of its
        // successor and are immutable. Re-writing the identical bytes stays
        // idempotent (crash-retry); extending or diverging is exactly the
        // continuity violation the append contract names.
        let serialized: Vec<Vec<u8>> = messages
            .iter()
            .map(|message| serde_json::to_vec(message).map_err(SessionStoreError::from))
            .collect::<Result<_, _>>()?;
        let end = base_seq.saturating_add(serialized.len() as u64);
        let divergence = |detail: String| SessionStoreError::TranscriptContinuityViolation {
            id: id.clone(),
            previous_revision: format!("superseded-strand:{strand}"),
            incoming_revision: format!("append-base-seq:{base_seq}"),
            reason: detail,
        };
        if end > link.splice.strand_len {
            return Err(divergence(format!(
                "append would extend strand {strand}, which was superseded by {} at \
                 {} rows",
                link.successor, link.splice.strand_len
            )));
        }
        let stored = resolve_strand_bytes_in_txn(tx, id, strand, base_seq..end, &links)?;
        if stored != serialized {
            return Err(divergence(format!(
                "append would overwrite superseded strand {strand} with different bytes"
            )));
        }
        return Ok(());
    }
    let existing = materialized_row_count_in_txn(tx, id, strand)?;
    if base_seq > existing {
        return Err(SessionStoreError::TranscriptContinuityViolation {
            id: id.clone(),
            previous_revision: format!("strand-rows:{existing}"),
            incoming_revision: format!("append-base-seq:{base_seq}"),
            reason: format!(
                "append at base_seq {base_seq} would leave a gap in strand {strand} with {existing} rows"
            ),
        });
    }
    let serialized: Vec<Vec<u8>> = messages
        .iter()
        .map(|message| serde_json::to_vec(message).map_err(SessionStoreError::from))
        .collect::<Result<_, _>>()?;
    let overlap_end = existing.min(base_seq + serialized.len() as u64);
    if overlap_end > base_seq {
        let stored = strand_row_bytes_in_txn(tx, id, strand, base_seq..overlap_end)?;
        for (offset, stored_bytes) in stored.iter().enumerate() {
            if stored_bytes != &serialized[offset] {
                return Err(SessionStoreError::TranscriptContinuityViolation {
                    id: id.clone(),
                    previous_revision: format!("strand:{strand} seq:{}", base_seq + offset as u64),
                    incoming_revision: "divergent-bytes".to_string(),
                    reason: format!(
                        "append would overwrite immutable row (strand {strand}, seq {}) with different bytes",
                        base_seq + offset as u64
                    ),
                });
            }
        }
    }
    let created_at_ms = now_millis();
    for (offset, bytes) in serialized.iter().enumerate() {
        let seq = base_seq + offset as u64;
        if seq < existing {
            continue;
        }
        let seq_i64 = i64::try_from(seq).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        tx.execute(
            "INSERT INTO session_strand_messages (session_id, strand, seq, message_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id.to_string(), strand.as_str(), seq_i64, bytes, created_at_ms],
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    }
    Ok(())
}

fn rewrite_row_count_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<u64, SessionStoreError> {
    let count: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM session_rewrites WHERE session_id = ?1",
            params![id.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    u64::try_from(count).map_err(|_| SessionStoreError::Corrupted(id.clone()))
}

struct RewriteRow {
    commit: TranscriptRewriteCommit,
    parent_strand: TranscriptStrandId,
    parent_len: u64,
    strand: TranscriptStrandId,
    strand_len: u64,
    /// Strict current compact-edge wire. Released 0.8.10 rows predate this
    /// column and remain `None` before the head's explicit lineage anchor.
    graph_edge_json: Option<Vec<u8>>,
}

/// Adopted rewrite rows (`rewrite_idx < max_idx_exclusive`), oldest first.
fn rewrite_rows_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    max_idx_exclusive: u64,
) -> Result<Vec<RewriteRow>, SessionStoreError> {
    let limit =
        i64::try_from(max_idx_exclusive).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    rewrite_rows_up_to_in_txn(tx, id, Some(limit))
}

/// Exact persisted rewrite tail `[min_idx_inclusive, max_idx_exclusive)`.
///
/// Activation uses this one-time read to prove that the physical head's
/// rewrite authority is an exact descendant of the frozen runtime boundary.
/// Returning the stored indices prevents a corrupt/gapped table from being
/// mistaken for a contiguous accumulator tail.
fn indexed_rewrite_rows_range_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    min_idx_inclusive: u64,
    max_idx_exclusive: u64,
) -> Result<Vec<(u64, RewriteRow)>, SessionStoreError> {
    let min_idx =
        i64::try_from(min_idx_inclusive).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let max_idx =
        i64::try_from(max_idx_exclusive).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let mut stmt = tx
        .prepare(
            "SELECT rewrite_idx, commit_json, parent_strand, parent_len, strand, strand_len,
                    graph_edge_json
             FROM session_rewrites
             WHERE session_id = ?1 AND rewrite_idx >= ?2 AND rewrite_idx < ?3
             ORDER BY rewrite_idx ASC",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let rows = stmt
        .query_map(params![id.to_string(), min_idx, max_idx], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<JsonColumnBytes>>(6)?
                    .map(JsonColumnBytes::into_bytes),
            ))
        })
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    #[cfg(test)]
    read_tally::add(|tally| tally.rewrite_documents += rows.len() as u64);
    rows.into_iter()
        .map(
            |(
                rewrite_idx,
                commit_json,
                parent_strand,
                parent_len,
                strand,
                strand_len,
                graph_edge_json,
            )| {
                let rewrite_idx = u64::try_from(rewrite_idx)
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
                let commit: TranscriptRewriteCommit = serde_json::from_slice(&commit_json)
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
                Ok((
                    rewrite_idx,
                    RewriteRow {
                        commit,
                        parent_strand: TranscriptStrandId::from_persisted(parent_strand),
                        parent_len: u64::try_from(parent_len)
                            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                        strand: TranscriptStrandId::from_persisted(strand),
                        strand_len: u64::try_from(strand_len)
                            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                        graph_edge_json,
                    },
                ))
            },
        )
        .collect()
}

/// Prove that `descendant` extends `ancestor` by the exact persisted rewrite
/// occurrence rows between their generation counters.
#[doc(hidden)]
pub fn verify_head_rewrite_prefix_descent_in_txn(
    tx: &Transaction<'_>,
    ancestor: &SessionHead,
    descendant: &SessionHead,
) -> Result<(), SessionStoreError> {
    if ancestor.id != descendant.id || ancestor.rewrite_count > descendant.rewrite_count {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: descendant.id.clone(),
            reason: "rewrite-prefix descent heads are unrelated or reversed".to_string(),
        });
    }
    refuse_rows_below_retention_cut_in_txn(tx, &descendant.id, ancestor.rewrite_count)?;
    let indexed = indexed_rewrite_rows_range_in_txn(
        tx,
        &descendant.id,
        ancestor.rewrite_count,
        descendant.rewrite_count,
    )?;
    let mut prefix = ancestor.rewrite_prefix.clone();
    for (offset, (stored_idx, row)) in indexed.iter().enumerate() {
        let expected_idx = ancestor
            .rewrite_count
            .checked_add(
                u64::try_from(offset)
                    .map_err(|_| SessionStoreError::Corrupted(descendant.id.clone()))?,
            )
            .ok_or_else(|| SessionStoreError::Corrupted(descendant.id.clone()))?;
        if *stored_idx != expected_idx {
            return Err(SessionStoreError::Corrupted(descendant.id.clone()));
        }
        prefix = prefix
            .extend(&row.commit)
            .map_err(SessionStoreError::from)?;
    }
    if prefix != descendant.rewrite_prefix {
        return Err(SessionStoreError::TranscriptContinuityViolation {
            id: descendant.id.clone(),
            previous_revision: ancestor.rewrite_prefix.digest().to_string(),
            incoming_revision: descendant.rewrite_prefix.digest().to_string(),
            reason: "persisted rewrite rows do not bridge runtime and physical prefix authority"
                .to_string(),
        });
    }
    Ok(())
}

fn rewrite_rows_up_to_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    limit: Option<i64>,
) -> Result<Vec<RewriteRow>, SessionStoreError> {
    let mut stmt = tx
        .prepare(
            "SELECT commit_json, parent_strand, parent_len, strand, strand_len,
                    graph_edge_json
             FROM session_rewrites
             WHERE session_id = ?1 AND (?2 IS NULL OR rewrite_idx < ?2)
             ORDER BY rewrite_idx ASC",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let rows = stmt
        .query_map(params![id.to_string(), limit], |row| {
            Ok((
                row.get::<_, JsonColumnBytes>(0)?.into_bytes(),
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<JsonColumnBytes>>(5)?
                    .map(JsonColumnBytes::into_bytes),
            ))
        })
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    rows.into_iter()
        .map(
            |(commit_json, parent_strand, parent_len, strand, strand_len, graph_edge_json)| {
                let commit: TranscriptRewriteCommit = serde_json::from_slice(&commit_json)
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
                Ok(RewriteRow {
                    commit,
                    parent_strand: TranscriptStrandId::from_persisted(parent_strand),
                    parent_len: u64::try_from(parent_len)
                        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                    strand: TranscriptStrandId::from_persisted(strand),
                    strand_len: u64::try_from(strand_len)
                        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                    graph_edge_json,
                })
            },
        )
        .collect()
}

fn insert_rewrite_row_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    rewrite_idx: u64,
    row: &RewriteRow,
) -> Result<(), SessionStoreError> {
    let commit_json = serde_json::to_vec(&row.commit).map_err(SessionStoreError::from)?;
    let idx = i64::try_from(rewrite_idx).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let parent_len =
        i64::try_from(row.parent_len).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let strand_len =
        i64::try_from(row.strand_len).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let graph_edge_json = row
        .graph_edge_json
        .as_deref()
        .ok_or_else(|| legacy_head_canonical_rewrite_error(id))?;
    // Replacing an unadopted row abandons its child strand outright — a full
    // transcript of rows that no verb can reach once the row that named them
    // is gone. Collect them here rather than waiting for a head write.
    let superseded_child: Option<String> = tx
        .query_row(
            "SELECT strand FROM session_rewrites WHERE session_id = ?1 AND rewrite_idx = ?2",
            params![id.to_string(), idx],
            |existing| existing.get::<_, String>(0),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .filter(|existing| existing != row.strand.as_str());
    tx.execute(
        "INSERT OR REPLACE INTO session_rewrites
             (session_id, rewrite_idx, parent_strand, parent_len, strand, strand_len,
              commit_json, graph_edge_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id.to_string(),
            idx,
            row.parent_strand.as_str(),
            parent_len,
            row.strand.as_str(),
            strand_len,
            commit_json,
            graph_edge_json,
            now_millis(),
        ],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    if let Some(abandoned) = superseded_child {
        let still_referenced: i64 = tx
            .query_row(
                "SELECT (SELECT COUNT(*) FROM session_rewrites
                          WHERE session_id = ?1 AND (parent_strand = ?2 OR strand = ?2))
                      + (SELECT COUNT(*) FROM session_heads
                          WHERE session_id = ?1 AND strand = ?2)
                      + (SELECT COUNT(*) FROM session_strand_links
                          WHERE session_id = ?1 AND successor = ?2)",
                params![id.to_string(), abandoned],
                |row| row.get(0),
            )
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        if still_referenced == 0 {
            for sql in [
                "DELETE FROM session_strand_messages WHERE session_id = ?1 AND strand = ?2",
                "DELETE FROM session_strand_links WHERE session_id = ?1 AND strand = ?2",
            ] {
                tx.execute(sql, params![id.to_string(), abandoned])
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
            }
        }
    }
    Ok(())
}

/// Exact current compact-edge bytes proved by the Session's validated graph.
///
/// Released 0.8.10 WholeBlob ingress validates and normalizes the graph before
/// this store seam runs. The store additionally binds every compact edge to
/// the exact ordered rewrite-prefix authority installed by that importer.
fn validated_graph_edge_bytes_for_session(
    session: &Session,
    expected_rewrite_prefix: &TranscriptRewritePrefixAccumulator,
) -> Result<Vec<Vec<u8>>, SessionStoreError> {
    let history = session
        .validated_transcript_history_state()
        .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
            id: session.id().clone(),
            reason: format!(
                "rewrite-edge migration requires validated compact transcript history: {error}"
            ),
        })?;
    let actual_count = history
        .as_ref()
        .map_or(0, |history| history.state().commit_count());
    if u64::try_from(actual_count).ok() != Some(expected_rewrite_prefix.occurrence_count()) {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: session.id().clone(),
            reason: format!(
                "validated graph carries {actual_count} rewrites but the imported rewrite prefix carries {}",
                expected_rewrite_prefix.occurrence_count()
            ),
        });
    }
    let Some(history) = history else {
        if expected_rewrite_prefix != &TranscriptRewritePrefixAccumulator::empty() {
            return Err(SessionStoreError::Corrupted(session.id().clone()));
        }
        return Ok(Vec::new());
    };
    // Head-canonical edge rows start at generation 1; a re-anchored graph
    // retired those edges and cannot be converted.
    if history.state().retired_count() != 0 {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: session.id().clone(),
            reason: format!(
                "transcript graph retired its first {} rewrite occurrence(s); head-canonical conversion needs the whole graph",
                history.state().retired_count()
            ),
        });
    }
    let mut prefix = TranscriptRewritePrefixAccumulator::empty();
    let mut edges = Vec::with_capacity(actual_count);
    for (index, edge) in history.state().edges().iter().enumerate() {
        let expected_generation = u64::try_from(index)
            .ok()
            .and_then(|index| index.checked_add(1))
            .ok_or_else(|| SessionStoreError::Corrupted(session.id().clone()))?;
        prefix = prefix
            .extend(edge.commit())
            .map_err(SessionStoreError::from)?;
        if edge.rewrite_generation() != expected_generation || edge.rewrite_prefix() != &prefix {
            return Err(SessionStoreError::Corrupted(session.id().clone()));
        }
        let bytes = edge.to_replay_bytes().map_err(SessionStoreError::from)?;
        let decoded =
            TranscriptRevisionEdge::from_replay_bytes(&bytes).map_err(SessionStoreError::from)?;
        if &decoded != edge.as_ref() {
            return Err(SessionStoreError::Corrupted(session.id().clone()));
        }
        edges.push(bytes);
    }
    if &prefix != expected_rewrite_prefix {
        return Err(SessionStoreError::Corrupted(session.id().clone()));
    }
    Ok(edges)
}

/// Fill the per-occurrence compact edge column from a validated
/// Session. This runs only in the explicit 0.8.10/WholeBlob conversion
/// transaction; ordinary current writes require the bytes to exist already.
fn backfill_rewrite_graph_edges_from_validated_session_in_txn(
    tx: &Transaction<'_>,
    session: &Session,
    expected_rewrite_prefix: &TranscriptRewritePrefixAccumulator,
) -> Result<(), SessionStoreError> {
    let id = session.id();
    let expected_rewrite_count = expected_rewrite_prefix.occurrence_count();
    let edges = validated_graph_edge_bytes_for_session(session, expected_rewrite_prefix)?;
    let history = session
        .validated_transcript_history_state()
        .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: format!(
                "rewrite-edge migration requires validated compact transcript history: {error}"
            ),
        })?;
    // Released 0.8.10 graphs predate transcript retention (0.8.51), so this
    // backfill keeps the whole-graph layout and refuses a re-anchored graph.
    let layout = strand_layout_for_history(session, history.as_ref())?;
    let rows = indexed_rewrite_rows_range_in_txn(tx, id, 0, expected_rewrite_count)?;
    if rows.len() != edges.len() || rows.len() != layout.rewrites.len() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let mut expected_layout_source = layout.anchor_strand.clone();
    let mut expected_source_len = u64::try_from(layout.serialized_anchor.len())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let mut expected_released_source = TranscriptStrandId::root();
    for (offset, (((rewrite_idx, row), edge_bytes), expected)) in
        rows.iter().zip(&edges).zip(&layout.rewrites).enumerate()
    {
        let expected_idx =
            u64::try_from(offset).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let edge = TranscriptRevisionEdge::from_replay_bytes(edge_bytes)
            .map_err(SessionStoreError::from)?;
        let layout_edge = validate_blob_rewrite_layout(
            id,
            offset,
            &expected_layout_source,
            expected_source_len,
            expected,
        )?;
        let expected_generation = expected_idx
            .checked_add(1)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if row.commit.rewrite_generation != 0 {
            // Only the released 0.8.10 writer omitted occurrence
            // generations and graph-edge bytes. A current-looking row with
            // a missing edge has no authorized migration provenance.
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let normalized_commit = expected.commit.clone();
        let expected_parent_len = expected
            .parent_base_seq
            .checked_add(
                u64::try_from(expected.serialized_parent_suffix.len())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            )
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        // Released 0.8.10 HeadCanonical rows predate occurrence-scoped
        // strand identities. Exact-append parents reused the preceding
        // revision/root id, non-append parents used rebase:{digest}, and
        // children used the revision digest itself. Validate that released
        // physical vocabulary here; current compact migrations never enter
        // this backfill because their edge bytes are written atomically.
        let expected_released_parent = if edge.parent_advance().exact_splice().is_some() {
            TranscriptStrandId::rebase(&row.commit.parent_revision)
        } else {
            expected_released_source.clone()
        };
        let expected_released_child = TranscriptStrandId::from_rewrite(&row.commit);
        if *rewrite_idx != expected_idx
            || normalized_commit.rewrite_generation != expected_generation
            || normalized_commit != *edge.commit()
            || edge != layout_edge
            || normalized_commit != expected.commit
            || row.parent_strand != expected_released_parent
            || row.parent_len != expected_parent_len
            || row.strand != expected_released_child
            || row.strand_len != expected.link_splice.strand_len
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        if row.commit != normalized_commit {
            let commit_json =
                serde_json::to_vec(&normalized_commit).map_err(SessionStoreError::from)?;
            let changed = tx
                .execute(
                    "UPDATE session_rewrites
                     SET commit_json = ?3
                     WHERE session_id = ?1 AND rewrite_idx = ?2",
                    params![
                        id.to_string(),
                        i64::try_from(*rewrite_idx)
                            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                        commit_json,
                    ],
                )
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            if changed != 1 {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
        }
        match row.graph_edge_json.as_deref() {
            Some(stored) if stored == edge_bytes.as_slice() => {}
            Some(_) => return Err(SessionStoreError::Corrupted(id.clone())),
            None => {
                let changed = tx
                    .execute(
                        "UPDATE session_rewrites
                         SET graph_edge_json = ?3
                         WHERE session_id = ?1 AND rewrite_idx = ?2
                           AND graph_edge_json IS NULL",
                        params![
                            id.to_string(),
                            i64::try_from(*rewrite_idx)
                                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                            edge_bytes,
                        ],
                    )
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                if changed != 1 {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
            }
        }
        expected_layout_source = expected.strand.clone();
        expected_released_source = expected_released_child;
        expected_source_len = expected.link_splice.strand_len;
    }
    Ok(())
}

fn post_anchor_rewrite_graph_edge_is_missing_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    start_rewrite_count: u64,
    end_rewrite_count: u64,
) -> Result<bool, SessionStoreError> {
    let start_rewrite_count =
        i64::try_from(start_rewrite_count).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let end_rewrite_count =
        i64::try_from(end_rewrite_count).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    tx.query_row(
        "SELECT 1 FROM session_rewrites
         WHERE session_id = ?1 AND rewrite_idx >= ?2 AND rewrite_idx < ?3
           AND graph_edge_json IS NULL
         LIMIT 1",
        params![id.to_string(), start_rewrite_count, end_rewrite_count],
        |_row| Ok(()),
    )
    .optional()
    .map(|row| row.is_some())
    .map_err(StoreError::from)
    .map_err(into_session_store_error)
}

fn validate_blob_parent_splice(
    id: &SessionId,
    parent_splice: &PreparedHeadCanonicalParentSplice,
    expected_source: &TranscriptStrandId,
    expected_bridge: &TranscriptStrandId,
    observed_bridge: &TranscriptStrandId,
    expected_source_len: u64,
) -> Result<(), SessionStoreError> {
    let splice = parent_splice.link_splice();
    let replacement_len = u64::try_from(parent_splice.serialized_replacement().len())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    if parent_splice.source_strand() != expected_source
        || observed_bridge != expected_bridge
        || observed_bridge == expected_source
        || replacement_len == 0
        || !splice.is_well_formed()
        || splice.strand_len != expected_source_len
        || splice.splice_end != splice.successor_end
        || splice.successor_len() != expected_source_len
        || splice.retained_rows() != replacement_len
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(())
}

fn validate_blob_rewrite_layout(
    id: &SessionId,
    rewrite_index: usize,
    expected_source: &TranscriptStrandId,
    expected_source_len: u64,
    rewrite: &StrandRewriteLayout,
) -> Result<TranscriptRevisionEdge, SessionStoreError> {
    let expected_generation = u64::try_from(rewrite_index)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?
        .checked_add(1)
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let edge = TranscriptRevisionEdge::from_replay_bytes(&rewrite.serialized_graph_edge)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let canonical_edge = edge.to_replay_bytes().map_err(SessionStoreError::from)?;
    let parent_suffix =
        serialized_messages_for_lineage_replay(id, edge.parent_advance().appended())?;
    let replacement = serialized_messages_for_lineage_replay(id, edge.rewrite().replacement())?;
    let messages_before_base = u64::try_from(edge.messages_before_base())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let messages_before = u64::try_from(edge.messages_before())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let messages_after = u64::try_from(edge.messages_after())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let (selection_start, selection_end) = rewrite.commit.selection.bounds();
    let selection_start =
        u64::try_from(selection_start).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let selection_end =
        u64::try_from(selection_end).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let replacement_len =
        u64::try_from(replacement.len()).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let expected_splice_end = selection_start
        .checked_add(replacement_len)
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let parent_len = rewrite
        .parent_base_seq
        .checked_add(
            u64::try_from(rewrite.serialized_parent_suffix.len())
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
        )
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let expected_child = TranscriptStrandId::from_rewrite_occurrence(&rewrite.commit);
    if canonical_edge != rewrite.serialized_graph_edge
        || edge.commit() != &rewrite.commit
        || edge.rewrite_generation() != expected_generation
        || rewrite.commit.rewrite_generation != expected_generation
        || messages_before_base != expected_source_len
        || rewrite.parent_base_seq != expected_source_len
        || parent_suffix != rewrite.serialized_parent_suffix
        || replacement != rewrite.serialized_replacement
        || parent_len != messages_before
        || rewrite.strand != expected_child
        || rewrite.strand == rewrite.parent_strand
        || !rewrite.link_splice.is_well_formed()
        || rewrite.link_splice.successor_len() != messages_before
        || rewrite.link_splice.strand_len != messages_after
        || rewrite.link_splice.splice_start != selection_start
        || rewrite.link_splice.splice_end != expected_splice_end
        || rewrite.link_splice.successor_end != selection_end
        || rewrite.link_splice.retained_rows() != replacement_len
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    match (
        &rewrite.parent_transition,
        edge.parent_advance().exact_splice(),
    ) {
        (PreparedHeadCanonicalParentTransition::ExactAppend, None) => {
            if rewrite.parent_strand != *expected_source {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
        }
        (
            PreparedHeadCanonicalParentTransition::ExactSplice(parent_splice),
            Some((at, replacement)),
        ) => {
            let expected_bridge =
                TranscriptStrandId::from_rewrite_parent_occurrence(&rewrite.commit);
            validate_blob_parent_splice(
                id,
                parent_splice,
                expected_source,
                &expected_bridge,
                &rewrite.parent_strand,
                expected_source_len,
            )?;
            let serialized = serialized_messages_for_lineage_replay(id, replacement)?;
            let splice = parent_splice.link_splice();
            let expected_start =
                u64::try_from(at).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
            let expected_end = expected_start
                .checked_add(
                    u64::try_from(replacement.len())
                        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                )
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            if serialized != parent_splice.serialized_replacement()
                || splice.splice_start != expected_start
                || splice.splice_end != expected_end
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
        }
        _ => return Err(SessionStoreError::Corrupted(id.clone())),
    }
    Ok(edge)
}

/// The whole-graph blob layout the released schema migrations replay.
///
/// No release before 0.8.51 retired transcript occurrences, so a released
/// envelope never holds a re-anchored graph, and one here refuses typed.
fn layout_for_blob_session(
    session: &Session,
) -> Result<(StrandLayout, SessionHead), SessionStoreError> {
    let (retained, head) = retained_layout_for_blob_session(session)?;
    if retained.retired_count() != 0 {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: session.id().clone(),
            reason: format!(
                "a released envelope predates transcript retention, but this graph retired its first {} rewrite occurrence(s)",
                retained.retired_count()
            ),
        });
    }
    Ok((retained.layout, head))
}

/// The blob layout of a session's retained transcript graph, and the head it
/// lays out to.
///
/// A re-anchored graph lays out only its retained occurrences: the anchor
/// strand holds the re-anchored anchor, retained rewrite `i` is generation
/// `retired_count + i + 1`, and the row lineage and rewrite prefix continue
/// from the retired base. The head is the one the same session's incremental
/// head-canonical rows prove.
fn retained_layout_for_blob_session(
    session: &Session,
) -> Result<(RetainedStrandLayout, SessionHead), SessionStoreError> {
    let id = session.id();
    let history = session
        .validated_transcript_history_state()
        .map_err(|err| SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: format!("stored transcript history state is malformed: {err}"),
        })?;
    let retained = strand_layout_for_retained_history(session, history.as_ref())?;
    let layout = &retained.layout;
    let retired_count = retained.retired_count();
    let laid_out_count = retired_count
        .checked_add(layout.rewrites.len())
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if layout.anchor_strand != TranscriptStrandId::root()
        || layout.head_len
            != u64::try_from(session.messages().len())
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?
        || history
            .as_ref()
            .map_or(0, |proved| proved.state().commit_count())
            != laid_out_count
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    // The retained edges continue the re-anchored anchor's own row-lineage
    // token (a splice lineage, not a flat hash of its rows) and the rewrite
    // prefix the retired occurrences sealed.
    let (mut row_lineage, mut rewrite_prefix) = match retained.retired_base.as_ref() {
        Some(base) => (
            base.anchor().row_prefix().clone(),
            base.retired().rewrite_prefix().clone(),
        ),
        None => (
            SessionMessageRowPrefixAccumulator::from_serialized_rows(&layout.serialized_anchor)?,
            TranscriptRewritePrefixAccumulator::empty(),
        ),
    };
    let mut current_strand = layout.anchor_strand.clone();
    let mut current_count = u64::try_from(layout.serialized_anchor.len())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    if row_lineage.row_count() != current_count {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    for (index, rewrite) in layout.rewrites.iter().enumerate() {
        let generation_index = retired_count
            .checked_add(index)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        let edge = validate_blob_rewrite_layout(
            id,
            generation_index,
            &current_strand,
            current_count,
            rewrite,
        )?;
        match &rewrite.parent_transition {
            PreparedHeadCanonicalParentTransition::ExactAppend => {}
            PreparedHeadCanonicalParentTransition::ExactSplice(parent_splice) => {
                let splice = parent_splice.link_splice();
                row_lineage = row_lineage.replace_serialized_range(
                    splice.splice_start,
                    splice.splice_end,
                    parent_splice.serialized_replacement(),
                )?;
            }
        }
        row_lineage = row_lineage.extend_serialized_rows(&rewrite.serialized_parent_suffix)?;
        let parent_count = rewrite
            .parent_base_seq
            .checked_add(
                u64::try_from(rewrite.serialized_parent_suffix.len())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            )
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if parent_count != rewrite.link_splice.successor_len()
            || row_lineage != *edge.parent_row_prefix()
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        row_lineage = row_lineage.replace_serialized_range(
            rewrite.link_splice.splice_start,
            rewrite.link_splice.successor_end,
            &rewrite.serialized_replacement,
        )?;
        rewrite_prefix = rewrite_prefix
            .extend(&rewrite.commit)
            .map_err(SessionStoreError::from)?;
        if row_lineage.row_count() != rewrite.link_splice.strand_len
            || row_lineage != *edge.result_witness().row_prefix()
            || rewrite_prefix != *edge.rewrite_prefix()
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        current_strand = rewrite.strand.clone();
        current_count = rewrite.link_splice.strand_len;
    }
    if layout.tail_base_seq != current_count {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    if layout.head_strand != current_strand {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    row_lineage = row_lineage.extend_serialized_rows(&layout.serialized_tail)?;
    if row_lineage.row_count() != layout.head_len {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let proved_rewrite_prefix = session
        .transcript_rewrite_prefix_authority()
        .unwrap_or_else(TranscriptRewritePrefixAccumulator::empty);
    if proved_rewrite_prefix.occurrence_count()
        != u64::try_from(laid_out_count).map_err(|_| SessionStoreError::Corrupted(id.clone()))?
        || proved_rewrite_prefix != rewrite_prefix
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let head = SessionHead::from_session_with_proved_inline_storage_authority(
        session,
        layout.head_strand.clone(),
        proved_rewrite_prefix,
        row_lineage,
    )?;
    Ok((retained, head))
}

fn persist_blob_strand_layout_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    layout: &StrandLayout,
) -> Result<(), SessionStoreError> {
    persist_blob_strand_rows_in_txn(tx, id, layout, 0)
}

/// Persist a retained blob layout and, for a re-anchored graph, the retired
/// base its cold replay starts from: the rows an incremental head-canonical
/// store keeps once it has retired the same occurrences.
fn persist_retained_blob_layout_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    retained: &RetainedStrandLayout,
) -> Result<(), SessionStoreError> {
    let first_generation = u64::try_from(retained.retired_count())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    persist_blob_strand_rows_in_txn(tx, id, &retained.layout, first_generation)?;
    let Some(base) = retained.retired_base.as_ref() else {
        return Ok(());
    };
    let retired_count =
        i64::try_from(first_generation).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let base_json = serde_json::to_vec(base).map_err(SessionStoreError::from)?;
    tx.execute(
        "INSERT INTO session_transcript_retirements
             (session_id, retired_count, base_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params![id.to_string(), retired_count, base_json, now_millis()],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(())
}

/// Persist `layout`'s strands, links and rewrite rows, the rewrite rows
/// numbered from generation index `first_generation`.
fn persist_blob_strand_rows_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    layout: &StrandLayout,
    first_generation: u64,
) -> Result<(), SessionStoreError> {
    reconcile_serialized_strand_rows_in_txn(
        tx,
        id,
        &layout.anchor_strand,
        0,
        &layout.serialized_anchor,
    )?;
    let mut expected_source = layout.anchor_strand.clone();
    let mut expected_source_len = u64::try_from(layout.serialized_anchor.len())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    for (index, rewrite) in layout.rewrites.iter().enumerate() {
        if rewrite.parent_base_seq != expected_source_len {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        match &rewrite.parent_transition {
            PreparedHeadCanonicalParentTransition::ExactAppend => {
                if rewrite.parent_strand != expected_source {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
            }
            PreparedHeadCanonicalParentTransition::ExactSplice(parent_splice) => {
                if parent_splice.source_strand() != &expected_source
                    || rewrite.parent_strand
                        != TranscriptStrandId::from_rewrite_parent_occurrence(&rewrite.commit)
                {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
                reconcile_exact_strand_link_in_txn(
                    tx,
                    id,
                    &rewrite.parent_strand,
                    parent_splice.source_strand(),
                    parent_splice.link_splice(),
                )?;
                reconcile_serialized_strand_rows_in_txn(
                    tx,
                    id,
                    &rewrite.parent_strand,
                    parent_splice.link_splice().splice_start,
                    parent_splice.serialized_replacement(),
                )?;
            }
        }
        reconcile_serialized_strand_rows_in_txn(
            tx,
            id,
            &rewrite.parent_strand,
            rewrite.parent_base_seq,
            &rewrite.serialized_parent_suffix,
        )?;
        let parent_len = rewrite
            .parent_base_seq
            .checked_add(
                u64::try_from(rewrite.serialized_parent_suffix.len())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            )
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if parent_len != rewrite.link_splice.successor_len()
            || rewrite.link_splice.strand_len
                != u64::try_from(rewrite.commit.messages_after)
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?
            || rewrite.link_splice.retained_rows()
                != u64::try_from(rewrite.serialized_replacement.len())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        insert_rewrite_row_in_txn(
            tx,
            id,
            u64::try_from(index)
                .ok()
                .and_then(|index| index.checked_add(first_generation))
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?,
            &RewriteRow {
                commit: rewrite.commit.clone(),
                parent_strand: rewrite.parent_strand.clone(),
                parent_len,
                strand: rewrite.strand.clone(),
                strand_len: rewrite.link_splice.strand_len,
                graph_edge_json: Some(rewrite.serialized_graph_edge.clone()),
            },
        )?;
        reconcile_exact_strand_link_in_txn(
            tx,
            id,
            &rewrite.strand,
            &rewrite.parent_strand,
            rewrite.link_splice,
        )?;
        reconcile_serialized_strand_rows_in_txn(
            tx,
            id,
            &rewrite.strand,
            rewrite.link_splice.splice_start,
            &rewrite.serialized_replacement,
        )?;
        expected_source = rewrite.strand.clone();
        expected_source_len = rewrite.link_splice.strand_len;
    }
    if layout.tail_base_seq != expected_source_len {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    if layout.head_strand != expected_source {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    reconcile_serialized_strand_rows_in_txn(
        tx,
        id,
        &layout.head_strand,
        layout.tail_base_seq,
        &layout.serialized_tail,
    )?;
    let final_count = layout
        .tail_base_seq
        .checked_add(
            u64::try_from(layout.serialized_tail.len())
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
        )
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if final_count != layout.head_len {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(())
}

fn blob_strand_messages(
    session: &Session,
    layout: &StrandLayout,
    strand: &TranscriptStrandId,
) -> Result<Vec<Message>, SessionStoreError> {
    if strand == &layout.head_strand {
        return Ok(session.messages().to_vec());
    }
    let history = session
        .validated_transcript_history_state()
        .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
            id: session.id().clone(),
            reason: format!("stored transcript history state is malformed: {error}"),
        })?;
    let Some(history) = history else {
        return Err(SessionStoreError::Corrupted(session.id().clone()));
    };

    // A physical strand is extended only while it remains the exact parent
    // of the next occurrence. Prefer that maximal parent body over the
    // shorter child endpoint when both names address the same strand.
    if let Some(rewrite) = layout
        .rewrites
        .iter()
        .find(|rewrite| &rewrite.parent_strand == strand)
    {
        return history
            .materialize_rewrite_parent(&rewrite.commit)
            .map(|body| body.messages)
            .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
                id: session.id().clone(),
                reason: format!("failed to materialize blob rewrite parent: {error}"),
            });
    }
    if let Some(rewrite) = layout
        .rewrites
        .iter()
        .find(|rewrite| &rewrite.strand == strand)
    {
        return history
            .materialize_rewrite_child(&rewrite.commit)
            .map(|body| body.messages)
            .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
                id: session.id().clone(),
                reason: format!("failed to materialize blob rewrite child: {error}"),
            });
    }
    if strand == &layout.anchor_strand {
        return Ok(history.state().anchor().messages().to_vec());
    }
    Err(SessionStoreError::Corrupted(session.id().clone()))
}

fn activate_realtime_component_in_txn(
    tx: &Transaction<'_>,
    session: &mut Session,
) -> Result<(), SessionStoreError> {
    // Activation is a representation migration only. The typed component event
    // suffix and its derived root are the authority; the caller binds that root
    // into the upgraded SessionHead in this transaction.
    session
        .activate_realtime_component_sidecar()
        .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
            id: session.id().clone(),
            reason: format!("failed to activate realtime component: {error}"),
        })?;
    if let Some(suffix) = session
        .prepare_realtime_component_event_suffix()
        .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
            id: session.id().clone(),
            reason: format!("failed to seal activated realtime component: {error}"),
        })?
    {
        reconcile_prepared_component_suffix_in_txn(tx, &suffix)?;
    }
    Ok(())
}

/// One-time migration: lay out the legacy blob's strands and head inside the
/// caller's transaction. The blob row is left untouched as a frozen archive
/// and is never read again once the head row exists.
///
/// With `staged_images` (an activation whose media stage stored the legacy
/// blob's inline images), the blob's session is laid out with every image it
/// holds inline rewritten to the blob reference that stage stored it under
/// ([`Session::with_inline_images_externalized`]), and an image the stage
/// did not store refuses typed before anything is written. The blob row
/// itself is not rewritten.
fn migrate_legacy_blob_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    staged_images: Option<&BTreeSet<meerkat_core::BlobId>>,
) -> Result<Option<(SessionHead, String)>, SessionStoreError> {
    let Some(session) = load_session_snapshot_in_txn(tx, id).map_err(into_session_store_error)?
    else {
        return Ok(None);
    };
    let session = match staged_images {
        Some(stored) => with_staged_inline_images(id, session, stored)?,
        None => session,
    };
    lay_out_blob_session_in_txn(tx, id, &session).map(Some)
}

/// `session` with the images it holds inline rewritten to the blob
/// references `stored` holds, refusing typed when it holds one `stored`
/// does not.
fn with_staged_inline_images(
    id: &SessionId,
    session: Session,
    stored: &BTreeSet<meerkat_core::BlobId>,
) -> Result<Session, SessionStoreError> {
    let externalized = session.with_inline_images_externalized().map_err(|error| {
        SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: format!("failed to move the legacy blob session's inline images out: {error}"),
        }
    })?;
    let Some(externalized) = externalized else {
        return Ok(session);
    };
    if let Some(unstored) = externalized
        .payloads
        .iter()
        .find(|payload| !stored.contains(&payload.blob_id))
    {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: format!(
                "the legacy blob session holds inline image {} that the media stage did not store; stage the media again",
                unstored.blob_id.as_str()
            ),
        });
    }
    Ok(externalized.session)
}

/// Lay out one whole-blob session document as this store's physical session:
/// its strands, settled rows and canonical head, inside the caller's
/// transaction. A re-anchored transcript graph lays out its retained
/// occurrences beside the retired base it persists.
fn lay_out_blob_session_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    session: &Session,
) -> Result<(SessionHead, String), SessionStoreError> {
    let (retained, head) = retained_layout_for_blob_session(session)?;
    persist_retained_blob_layout_in_txn(tx, id, &retained)?;
    // Blob activation is the explicit one-time full-history path. Settle its
    // current store-issued anchor before publishing the canonical head so all
    // subsequent ordinary resumes start from direct rows regardless of how
    // many historical overlay edges the released blob contained.
    let links = strand_links_in_txn(tx, id)?;
    validate_strand_links_acyclic(id, &links)?;
    let settled =
        settle_resolved_strand_direct_in_txn(tx, id, &head.strand, head.message_count, &links)?;
    let expected = session
        .messages()
        .iter()
        .map(|message| serde_json::to_vec(message).map_err(SessionStoreError::from))
        .collect::<Result<Vec<_>, _>>()?;
    if settled != expected {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let token = write_head_row_only_in_txn(tx, &head)?;
    Ok((head, token))
}

/// Head row if present; otherwise migrate a legacy blob in this transaction
/// (the first incremental WRITE migrates; reads synthesize without writing).
fn ensure_head_canonical_for_write_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<Option<(SessionHead, String)>, SessionStoreError> {
    ensure_head_canonical_for_write_with_staged_images_in_txn(tx, id, None)
}

fn ensure_head_canonical_for_write_with_staged_images_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    staged_images: Option<&BTreeSet<meerkat_core::BlobId>>,
) -> Result<Option<(SessionHead, String)>, SessionStoreError> {
    if let Some((head, stored_token)) = head_row_in_txn(tx, id)? {
        if session_head_cas_token(&head)? != stored_token {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let replay_start = head
            .row_lineage_anchor
            .as_ref()
            .map_or(0, |anchor| anchor.rewrite_count());
        let missing_graph_edge = post_anchor_rewrite_graph_edge_is_missing_in_txn(
            tx,
            id,
            replay_start,
            head.rewrite_count,
        )?;
        if head.message_row_prefix.is_some()
            && head.row_lineage_anchor.is_some()
            && !missing_graph_edge
        {
            return Ok(Some((head, stored_token)));
        }
        if head.realtime_event_prefix.is_some() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        if head.row_lineage_anchor.as_ref().is_some_and(|anchor| {
            anchor.rewrite_count() != head.rewrite_count
                || anchor.strand() != &head.strand
                || anchor.message_count() != head.message_count
        }) {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        // Released 0.8.10 canonical heads carried only the semantic transcript
        // digest, or no current replay anchor/compact edge column. Verify its
        // exact rows and validated compact graph, backfill every adopted edge,
        // and seed the current lineage anchor in this one transaction.
        let links = strand_links_in_txn(tx, id)?;
        validate_strand_links_acyclic(id, &links)?;
        let serialized_rows =
            resolve_strand_bytes_in_txn(tx, id, &head.strand, 0..head.message_count, &links)?;
        let session = head
            .clone()
            .into_session_from_serialized_rows(serialized_rows.clone())?;
        let proved_rewrite_prefix = session
            .transcript_rewrite_prefix_authority()
            .unwrap_or_else(TranscriptRewritePrefixAccumulator::empty);
        if proved_rewrite_prefix.occurrence_count() != head.rewrite_count
            || (head.rewrite_prefix.occurrence_count() == head.rewrite_count
                && head.rewrite_prefix != proved_rewrite_prefix)
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        backfill_rewrite_graph_edges_from_validated_session_in_txn(
            tx,
            &session,
            &proved_rewrite_prefix,
        )?;
        let exact_prefix =
            SessionMessageRowPrefixAccumulator::from_serialized_rows(&serialized_rows)?;
        let upgraded = SessionHead::from_session_with_proved_inline_storage_authority(
            &session,
            head.strand,
            proved_rewrite_prefix,
            exact_prefix,
        )?;
        let settled = settle_resolved_strand_direct_in_txn(
            tx,
            id,
            &upgraded.strand,
            upgraded.message_count,
            &links,
        )?;
        if settled != serialized_rows {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let upgraded_token = write_head_row_only_in_txn(tx, &upgraded)?;
        return Ok(Some((upgraded, upgraded_token)));
    }
    migrate_legacy_blob_in_txn(tx, id, staged_images)
}

/// Read the exact physical canonical head and stored token in a co-tenant
/// runtime transaction, without materializing message rows.
///
/// The caller owns semantic/runtime-authority comparison. This seam only
/// ensures both facts come from the same transaction snapshot and never
/// synthesizes or migrates a missing head.
#[doc(hidden)]
pub fn load_head_canonical_for_runtime_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<Option<(SessionHead, String)>, SessionStoreError> {
    let current = head_row_in_txn(tx, id)?;
    if let Some((head, stored_token)) = current.as_ref()
        && session_head_cas_token(head)? != *stored_token
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    if let Some((head, _)) = current.as_ref()
        && head.message_row_prefix.is_none()
    {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: "canonical head predates exact message-row authority; explicit conversion has not completed"
                .to_string(),
        });
    }
    if let Some((head, _)) = current.as_ref()
        && head.realtime_event_prefix.is_none()
    {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason:
                "canonical head predates the authenticated realtime component root; explicit activation has not completed"
                    .to_string(),
        });
    }
    Ok(current)
}

/// The CAS token stored with `id`'s physical head row, read without decoding
/// the head; `None` when the store holds no head for `id`.
///
/// RuntimeStore compares it with each runtime authority's committed token at
/// open, so only an authority that disagrees with its physical head is read
/// further.
#[doc(hidden)]
pub fn stored_head_token_for_runtime_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<Option<String>, SessionStoreError> {
    stored_head_token_reader_for_runtime_in_txn(tx)(id)
}

/// Read the physical tokens during the runtime's authority scan. Prepare only
/// on the first lookup, so an empty scan issues no new SQL. The statement is
/// local to this transaction and never retains a token for a later repair.
#[doc(hidden)]
pub fn stored_head_token_reader_for_runtime_in_txn<'tx>(
    tx: &'tx Transaction<'_>,
) -> impl FnMut(&SessionId) -> Result<Option<String>, SessionStoreError> + 'tx {
    let mut statement = None;
    move |id| {
        let query = match &mut statement {
            Some(query) => query,
            None => statement.insert(
                tx.prepare("SELECT cas_token FROM session_heads WHERE session_id = ?1")
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?,
            ),
        };
        query
            .query_row(params![id.to_string()], |row| row.get::<_, String>(0))
            .optional()
            .map_err(StoreError::from)
            .map_err(into_session_store_error)
    }
}

/// Attach the authenticated metadata projection to one exact current physical
/// head without materializing transcript rows.
///
/// RuntimeStore uses this bounded co-tenant seam when an idempotent retry must
/// re-prove its body-free catalog projection. The point check keeps a stale or
/// synthetic head from borrowing the physical metadata owner.
#[doc(hidden)]
pub fn materialize_physical_head_metadata_for_runtime_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<SessionHead, SessionStoreError> {
    let (current, stored_token) = head_row_in_txn(tx, &head.id)?
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    if &current != head || session_head_cas_token(head)? != stored_token {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }
    let mut materialized = head.clone();
    attach_head_metadata_projection(
        tx,
        &mut materialized,
        HeadMetadataProjectionOwner::PhysicalHead,
    )?;
    Ok(materialized)
}

/// Read the authenticated runtime-boundary metadata without transcript rows.
/// The caller holds the exact runtime authority check in this transaction.
#[doc(hidden)]
pub fn materialize_runtime_boundary_metadata_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<serde_json::Map<String, serde_json::Value>, SessionStoreError> {
    let mut materialized = head.clone();
    attach_head_metadata_projection(
        tx,
        &mut materialized,
        HeadMetadataProjectionOwner::RuntimeBoundary,
    )?;
    materialized.materialized_metadata()
}

/// Materialize one exact retained head inside a co-tenant recovery
/// transaction.
///
/// This exceptional seam may resolve and decode `O(document)` strand rows. It
/// exists only so recovery can re-prove a runtime-authorized predecessor head
/// after a newer physical head replaced it; ordinary commits must use the
/// bounded prepared-mutation helper instead.
#[doc(hidden)]
pub fn materialize_runtime_boundary_head_canonical_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<Session, SessionStoreError> {
    Ok(verify_runtime_boundary_head_canonical_in_txn(tx, head)?
        .session()
        .as_ref()
        .clone())
}

/// Materialize the current physical head for an explicit co-tenant runtime
/// check. The caller must separately bind it to the current head row/token in
/// the same transaction.
#[doc(hidden)]
pub fn materialize_physical_head_canonical_for_runtime_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<Session, SessionStoreError> {
    Ok(verify_physical_head_canonical_in_txn(tx, head)?
        .session()
        .as_ref()
        .clone())
}

/// Verify one retained runtime-boundary head against its exact metadata
/// owner reference plus the raw durable row/component vectors.
#[doc(hidden)]
pub fn verify_runtime_boundary_head_canonical_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<meerkat_core::VerifiedSessionHeadMaterialization, SessionStoreError> {
    verify_head_canonical_with_metadata_owner_in_txn(
        tx,
        head,
        HeadMetadataProjectionOwner::RuntimeBoundary,
    )
}

/// Verify one HeadCanonical head that is both the retained runtime boundary
/// and the current physical head.
///
/// The result carries every check of both single-owner verifications while
/// replaying the rows once: the runtime-boundary metadata owner must
/// reproduce the head's authenticated metadata identity, and the rows are
/// verified as the physical head, including its exact physical row shape (no
/// row beyond the head, exact linked-strand extent). A caller may therefore
/// use the materialization wherever [`IncrementalSessionStore::materialize_head`]
/// of the same head would have been used.
///
/// The caller must already have proved the physical head row equal to
/// `head` in this transaction.
#[doc(hidden)]
pub fn verify_aligned_runtime_boundary_head_canonical_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<meerkat_core::VerifiedSessionHeadMaterialization, SessionStoreError> {
    let mut boundary = head.clone();
    attach_head_metadata_projection(
        tx,
        &mut boundary,
        HeadMetadataProjectionOwner::RuntimeBoundary,
    )?;
    verify_physical_head_canonical_in_txn(tx, head)
}

fn verify_physical_head_canonical_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<meerkat_core::VerifiedSessionHeadMaterialization, SessionStoreError> {
    verify_head_canonical_with_metadata_owner_in_txn(
        tx,
        head,
        HeadMetadataProjectionOwner::PhysicalHead,
    )
}

fn serialized_messages_for_lineage_replay(
    id: &SessionId,
    messages: &[Message],
) -> Result<Vec<Vec<u8>>, SessionStoreError> {
    messages
        .iter()
        .map(|message| {
            serde_json::to_vec(message).map_err(|error| {
                SessionStoreError::InvalidTranscriptRewrite {
                    id: id.clone(),
                    reason: format!(
                        "compact rewrite edge contains an unserializable message: {error}"
                    ),
                }
            })
        })
        .collect()
}

/// Verify that one linked strand owns exactly its replacement span plus the
/// direct append tail after the link's immutable endpoint.
///
/// A replacement-only strand is sparse, so `MAX(seq) + 1` may be far below
/// its logical message count. Once a non-empty tail exists, however, its last
/// row must be the logical tip. Keeping this distinction avoids rejecting a
/// healthy empty-tail rewrite while still detecting stray rows beyond a head.
fn verify_linked_strand_physical_shape_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    link: &StrandLinkRow,
    logical_count: u64,
) -> Result<(), SessionStoreError> {
    if logical_count < link.splice.strand_len {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let tail_len = logical_count
        .checked_sub(link.splice.strand_len)
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let expected_owned_rows = link
        .splice
        .retained_rows()
        .checked_add(tail_len)
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if materialized_row_count_in_txn(tx, id, strand)? != expected_owned_rows {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let expected_extent = if tail_len > 0 {
        logical_count
    } else if link.splice.retained_rows() > 0 {
        link.splice.splice_end
    } else {
        0
    };
    if physical_row_extent_in_txn(tx, id, strand)? != expected_extent {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(())
}

fn head_has_current_row_lineage_anchor(head: &SessionHead) -> Result<bool, SessionStoreError> {
    let Some(anchor) = head.row_lineage_anchor.as_ref() else {
        return Ok(false);
    };
    let prefix = head
        .message_row_prefix
        .as_ref()
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    Ok(anchor.rewrite_count() == head.rewrite_count
        && anchor.strand() == &head.strand
        && anchor.message_count() == head.message_count
        && anchor.prefix() == prefix)
}

/// Whether `head`'s row-lineage anchor sits at its own rewrite generation
/// and strand: the origin a rewrite mutation rotates to. It seals the last
/// edge's result, so it may end before the head when the mutation also
/// persisted a live tail after that result.
fn head_has_rotated_row_lineage_anchor(head: &SessionHead) -> bool {
    head.row_lineage_anchor.as_ref().is_some_and(|anchor| {
        anchor.rewrite_count() == head.rewrite_count
            && anchor.strand() == &head.strand
            && anchor.message_count() <= head.message_count
    })
}

/// Verify a rotated anchor against the head's settled direct rows: its sealed
/// rows reproduce the anchor's flat commitment, and its lineage accumulator
/// extended by the live tail reproduces the head's.
fn verify_rotated_anchor_rows(
    head: &SessionHead,
    rows: &[Vec<u8>],
) -> Result<(), SessionStoreError> {
    let anchor = head
        .row_lineage_anchor
        .as_ref()
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    let sealed = usize::try_from(anchor.message_count())
        .map_err(|_| SessionStoreError::Corrupted(head.id.clone()))?;
    let (anchor_rows, tail_rows) = rows
        .split_at_checked(sealed)
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    let observed = SessionMessageRowPrefixAccumulator::from_serialized_rows(anchor_rows)?;
    let head_prefix = head
        .message_row_prefix
        .as_ref()
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    if observed != *anchor.materialized_prefix()
        || anchor.prefix().extend_serialized_rows(tail_rows)? != *head_prefix
    {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }
    Ok(())
}

fn verify_direct_rotated_anchor_rows_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<(), SessionStoreError> {
    if !head_has_rotated_row_lineage_anchor(head)
        || strand_link_in_txn(tx, &head.id, &head.strand)?.is_some()
        || materialized_row_count_in_txn(tx, &head.id, &head.strand)? != head.message_count
        || physical_row_extent_in_txn(tx, &head.id, &head.strand)? != head.message_count
    {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }
    let rows = strand_row_bytes_in_txn(tx, &head.id, &head.strand, 0..head.message_count)?;
    verify_rotated_anchor_rows(head, &rows)
}

struct ReplayedHeadCanonicalRows {
    serialized_rows: Vec<Vec<u8>>,
    lineage: meerkat_core::session_store::VerifiedSessionRowLineageReplay,
    history: Option<VerifiedHeadCanonicalTranscriptHistory>,
    verify_flat_rows: bool,
    #[cfg(test)]
    decoded_rewrite_count: u64,
    #[cfg(test)]
    loaded_link_row_count: usize,
}

/// Reconstruct the compact domain graph from the out-of-line edge rows owned
/// by HeadCanonical storage.
///
/// Current-head row replay remains bounded by its lineage anchor. History
/// restoration separately decodes each compact edge once and resolves only the
/// original graph anchor document, avoiding both EventStore authority and the
/// former `rewrites × document` body materialization.
fn replay_head_canonical_history_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<Option<VerifiedHeadCanonicalTranscriptHistory>, SessionStoreError> {
    Ok(replay_head_canonical_history_with_rows_in_txn(tx, head)?.map(|replayed| replayed.history))
}

/// What [`replay_head_canonical_history_with_rows_in_txn`] rebuilt, with what
/// it read for it: every rewrite row the store retains for the session, in
/// order, the first at `first_generation`, and the head strand's rows after
/// the graph's final endpoint.
struct ReplayedHeadCanonicalHistory {
    history: VerifiedHeadCanonicalTranscriptHistory,
    first_generation: u64,
    rows: Vec<(u64, RewriteRow)>,
    live_tail: HistoryLiveTail,
}

/// The rows of a head's strand from `base` to the head's message count, as
/// the history replay read them.
struct HistoryLiveTail {
    base: u64,
    rows: Vec<Vec<u8>>,
}

/// [`replay_head_canonical_history_in_txn`], answering the rewrite rows and
/// the tail rows it read beside the graph, for a caller that replays row
/// lineage from them in the same transaction and so need not read them
/// again.
fn replay_head_canonical_history_with_rows_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<Option<ReplayedHeadCanonicalHistory>, SessionStoreError> {
    let id = &head.id;
    if head.rewrite_count == 0 {
        if head.rewrite_prefix != TranscriptRewritePrefixAccumulator::empty()
            || head.graph_prefix.is_some()
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        return Ok(None);
    }
    let graph_prefix = head
        .graph_prefix
        .as_ref()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    // A re-anchored graph replays only the retained rows after its persisted
    // retirement base; the rows below the cut are gone.
    let base = transcript_retirement_in_txn(tx, id)?;
    let first_generation = match base.as_ref() {
        Some(base) => u64::try_from(base.retired_count())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
        None => 0,
    };
    if first_generation >= head.rewrite_count {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let indexed = indexed_rewrite_rows_range_in_txn(tx, id, first_generation, head.rewrite_count)?;
    if u64::try_from(indexed.len()).ok() != Some(head.rewrite_count - first_generation) {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let mut rewrite_prefix = base
        .as_ref()
        .map_or_else(TranscriptRewritePrefixAccumulator::empty, |base| {
            base.retired().rewrite_prefix().clone()
        });
    let mut edges = Vec::with_capacity(indexed.len());
    for (offset, (rewrite_idx, row)) in indexed.iter().enumerate() {
        let expected_idx = u64::try_from(offset)
            .ok()
            .and_then(|offset| offset.checked_add(first_generation))
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if *rewrite_idx != expected_idx {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        rewrite_prefix = rewrite_prefix
            .extend(&row.commit)
            .map_err(SessionStoreError::from)?;
        let edge_bytes = row
            .graph_edge_json
            .as_deref()
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        let edge = TranscriptRevisionEdge::from_replay_bytes(edge_bytes)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let canonical = edge.to_replay_bytes().map_err(SessionStoreError::from)?;
        if canonical.as_slice() != edge_bytes
            || edge.commit() != &row.commit
            || edge.rewrite_generation()
                != expected_idx
                    .checked_add(1)
                    .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?
            || edge.rewrite_prefix() != &rewrite_prefix
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        edges.push(edge);
    }
    if rewrite_prefix != head.rewrite_prefix {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }

    let history = match base {
        Some(base) => ValidatedTranscriptHistory::from_store_replayed_retired_graph(
            base,
            edges,
            &head.rewrite_prefix,
            graph_prefix,
        )
        .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: format!("failed to restore store-owned re-anchored transcript graph: {error}"),
        })?,
        None => replay_whole_head_canonical_graph_in_txn(tx, head, &indexed, edges, graph_prefix)?,
    };
    let (history, live_tail) = bind_replayed_history_live_tail_in_txn(tx, head, &indexed, history)?;
    Ok(Some(ReplayedHeadCanonicalHistory {
        history,
        first_generation,
        rows: indexed,
        live_tail,
    }))
}

/// The pre-retention replay: resolve the original graph anchor from the
/// first rewrite's parent strand and rebuild the whole graph.
fn replay_whole_head_canonical_graph_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    indexed: &[(u64, RewriteRow)],
    edges: Vec<TranscriptRevisionEdge>,
    graph_prefix: &TranscriptGraphPrefixAccumulator,
) -> Result<ValidatedTranscriptHistory, SessionStoreError> {
    let id = &head.id;
    let first_row = &indexed
        .first()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?
        .1;
    let first_edge = edges
        .first()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let mut topology_roots = Vec::with_capacity(
        indexed
            .len()
            .checked_mul(2)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?,
    );
    for (_, row) in indexed {
        topology_roots.push(row.parent_strand.clone());
        topology_roots.push(row.strand.clone());
    }
    let links = bounded_strand_links_for_roots_in_txn(
        tx,
        id,
        &topology_roots,
        ordinary_topology_hop_budget(head, 0)?,
    )?;
    let anchor_strand = if first_edge.parent_advance().exact_splice().is_some() {
        links
            .get(first_row.parent_strand.as_str())
            .map(|link| link.successor.clone())
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?
    } else {
        first_row.parent_strand.clone()
    };
    let anchor_count = u64::try_from(first_edge.messages_before_base())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let anchor_rows = resolve_strand_bytes_in_txn(tx, id, &anchor_strand, 0..anchor_count, &links)?;
    let anchor_prefix = SessionMessageRowPrefixAccumulator::from_serialized_rows(&anchor_rows)?;
    // The exact prefix has consumed these bytes. Reserve from the fetched
    // row count and release each row as it decodes, before graph validation.
    let mut anchor_messages = Vec::with_capacity(anchor_rows.len());
    for bytes in anchor_rows {
        anchor_messages.push(
            serde_json::from_slice::<Message>(&bytes)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
        );
    }
    let anchor_revision = first_edge.base_revision().to_string();
    ValidatedTranscriptHistory::from_store_replayed_compact_graph(
        anchor_revision,
        anchor_messages,
        anchor_prefix,
        edges,
        &head.rewrite_prefix,
        graph_prefix,
    )
    .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
        id: id.clone(),
        reason: format!("failed to restore store-owned compact transcript graph: {error}"),
    })
}

/// Bind a replayed graph's final endpoint plus the head strand's direct
/// tail rows to the physical head's current row prefix. Answers the tail
/// rows it read beside the bound graph.
fn bind_replayed_history_live_tail_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    indexed: &[(u64, RewriteRow)],
    history: ValidatedTranscriptHistory,
) -> Result<(VerifiedHeadCanonicalTranscriptHistory, HistoryLiveTail), SessionStoreError> {
    let id = &head.id;
    let endpoint_count = history
        .final_endpoint_row_prefix()
        .map(SessionMessageRowPrefixAccumulator::row_count)
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let last_strand = &indexed
        .last()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?
        .1
        .strand;
    if last_strand != &head.strand || endpoint_count > head.message_count {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let live_tail =
        strand_row_bytes_in_txn(tx, id, &head.strand, endpoint_count..head.message_count)?;
    let current = head
        .message_row_prefix
        .as_ref()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let history = VerifiedHeadCanonicalTranscriptHistory::bind_serialized_live_tail(
        history, &live_tail, current,
    )?;
    Ok((
        history,
        HistoryLiveTail {
            base: endpoint_count,
            rows: live_tail,
        },
    ))
}

/// Cold-replay one head's exact operation lineage after its bounded anchor.
///
/// The anchor already binds the exact row and rewrite-prefix accumulators proved
/// before it. Ordinary materialization therefore resolves the anchor document
/// once and decodes only post-anchor rewrite edges; pre-anchor history belongs
/// to explicit audit/migration paths. The final logical document is resolved
/// once, or is the anchor document and the tail after it where no rewrite
/// follows the anchor and the head's strand owns its rows, and semantic
/// verification remains in core.
fn replay_head_canonical_rows_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    owner: HeadMetadataProjectionOwner,
) -> Result<ReplayedHeadCanonicalRows, SessionStoreError> {
    let id = &head.id;
    let replayed_history = replay_head_canonical_history_with_rows_in_txn(tx, head)?;
    let anchor = head.row_lineage_anchor.as_ref().ok_or_else(|| {
        SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: "current canonical head has no bounded row-lineage anchor".to_string(),
        }
    })?;
    refuse_rows_below_retention_cut_in_txn(tx, id, anchor.rewrite_count())?;
    let post_anchor_rewrite_count = head
        .rewrite_count
        .checked_sub(anchor.rewrite_count())
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    // The rewrite rows after the anchor. The history replay read every row
    // the store retains for the session in this transaction, and the anchor
    // is not below the retention cut, so they are the tail of what it read.
    let (history, indexed, history_tail) = match replayed_history {
        Some(ReplayedHeadCanonicalHistory {
            history,
            first_generation,
            mut rows,
            live_tail,
        }) => {
            let before_anchor = anchor
                .rewrite_count()
                .checked_sub(first_generation)
                .and_then(|before| usize::try_from(before).ok())
                .filter(|before| *before <= rows.len())
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            (
                Some(history),
                rows.split_off(before_anchor),
                Some(live_tail),
            )
        }
        None => (None, Vec::new(), None),
    };
    if u64::try_from(indexed.len()).ok() != Some(post_anchor_rewrite_count) {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let mut topology_roots = Vec::with_capacity(
        indexed
            .len()
            .checked_mul(2)
            .and_then(|count| count.checked_add(2))
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?,
    );
    topology_roots.push(anchor.strand().clone());
    topology_roots.push(head.strand.clone());
    for (_, row) in &indexed {
        topology_roots.push(row.parent_strand.clone());
        topology_roots.push(row.strand.clone());
    }
    let hop_budget = ordinary_topology_hop_budget(head, 0)?;
    let links = bounded_strand_links_for_roots_in_txn(tx, id, &topology_roots, hop_budget)?;
    let anchor_rows =
        resolve_strand_bytes_in_txn(tx, id, anchor.strand(), 0..anchor.message_count(), &links)?;
    let observed_anchor = SessionMessageRowPrefixAccumulator::from_serialized_rows(&anchor_rows)?;
    if &observed_anchor != anchor.materialized_prefix() {
        return Err(SessionStoreError::TranscriptContinuityViolation {
            id: id.clone(),
            previous_revision: anchor.materialized_prefix().digest().to_string(),
            incoming_revision: observed_anchor.digest().to_string(),
            reason: "physical anchor rows do not reproduce the sealed lineage origin".to_string(),
        });
    }
    let mut rewrite_prefix = anchor.rewrite_prefix().clone();
    let mut replay = head.begin_row_lineage_replay()?;
    let mut current_strand = anchor.strand().clone();
    let mut current_count = anchor.message_count();
    // Releases before 0.8.51 minted a rotated anchor that also sealed the
    // live tail persisted after its edge's result, so the next edge's base
    // sits below the anchor's end. Replay such a head from the sealed edge's
    // result instead; the core accepts that origin only when it reproduces
    // the anchor's lineage over the anchor's own rows.
    if let Some((_, first_row)) = indexed.first() {
        let first_edge = TranscriptRevisionEdge::from_replay_bytes(
            first_row
                .graph_edge_json
                .as_deref()
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?,
        )
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let first_base = u64::try_from(first_edge.messages_before_base())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        if first_base < anchor.message_count() {
            let sealed_idx = anchor
                .rewrite_count()
                .checked_sub(1)
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            let sealed =
                indexed_rewrite_rows_range_in_txn(tx, id, sealed_idx, anchor.rewrite_count())?;
            let [(_, sealed_row)] = sealed.as_slice() else {
                return Err(SessionStoreError::Corrupted(id.clone()));
            };
            let sealed_bytes = sealed_row
                .graph_edge_json
                .as_deref()
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            let sealed_edge = TranscriptRevisionEdge::from_replay_bytes(sealed_bytes)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
            if sealed_edge
                .to_replay_bytes()
                .map_err(SessionStoreError::from)?
                .as_slice()
                != sealed_bytes
                || sealed_edge.commit() != &sealed_row.commit
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            let result_count = sealed_edge.messages_after();
            let tail_rows = anchor_rows
                .get(result_count..)
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            replay = head.begin_row_lineage_replay_from_released_rotated_anchor(
                &sealed_edge,
                &sealed_row.strand,
                tail_rows,
            )?;
            current_count = u64::try_from(result_count)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
            tracing::warn!(
                session_id = %id,
                anchor_rewrite_count = anchor.rewrite_count(),
                anchor_message_count = anchor.message_count(),
                replay_origin_message_count = current_count,
                "replaying a pre-0.8.51 rotated row-lineage anchor from its sealed edge result; the next rewrite re-mints it"
            );
        }
    }
    let mut final_replayed_endpoint = None;
    let mut decoded_rewrite_count = 0_u64;

    for (offset, (rewrite_idx, row)) in indexed.iter().enumerate() {
        let expected_idx = anchor
            .rewrite_count()
            .checked_add(
                u64::try_from(offset).map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            )
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if *rewrite_idx != expected_idx {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        rewrite_prefix = rewrite_prefix
            .extend(&row.commit)
            .map_err(SessionStoreError::from)?;
        let edge_bytes = row
            .graph_edge_json
            .as_deref()
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        let edge = TranscriptRevisionEdge::from_replay_bytes(edge_bytes)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        decoded_rewrite_count = decoded_rewrite_count
            .checked_add(1)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        let canonical_edge_bytes = edge.to_replay_bytes().map_err(SessionStoreError::from)?;
        if canonical_edge_bytes.as_slice() != edge_bytes
            || edge.commit() != &row.commit
            || edge.rewrite_generation()
                != expected_idx
                    .checked_add(1)
                    .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?
            || edge.rewrite_prefix() != &rewrite_prefix
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let messages_before_base = u64::try_from(edge.messages_before_base())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let messages_before = u64::try_from(edge.messages_before())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let messages_after = u64::try_from(edge.messages_after())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        if messages_before_base < current_count
            || (offset > 0 && messages_before_base != current_count)
            || row.parent_len != messages_before
            || row.strand_len != messages_after
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }

        let appended =
            serialized_messages_for_lineage_replay(id, edge.parent_advance().appended())?;
        let base_bridge = strand_row_bytes_in_txn(
            tx,
            id,
            &row.parent_strand,
            current_count..messages_before_base,
        )?;
        let mut parent_suffix = base_bridge;
        parent_suffix.extend(appended);
        let parent_count = current_count
            .checked_add(
                u64::try_from(parent_suffix.len())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            )
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if parent_count != messages_before {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }

        if let Some((at, replacement_messages)) = edge.parent_advance().exact_splice() {
            let expected_bridge = TranscriptStrandId::from_rewrite_parent_occurrence(&row.commit);
            let bridge_link = links
                .get(row.parent_strand.as_str())
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            let replacement = serialized_messages_for_lineage_replay(id, replacement_messages)?;
            let splice_start =
                u64::try_from(at).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
            let splice_end = splice_start
                .checked_add(
                    u64::try_from(replacement.len())
                        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                )
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
            if replacement.is_empty()
                || row.parent_strand != expected_bridge
                || bridge_link.successor != current_strand
                || !bridge_link.splice.is_well_formed()
                || bridge_link.splice.strand_len != current_count
                || bridge_link.splice.splice_start != splice_start
                || bridge_link.splice.splice_end != splice_end
                || bridge_link.splice.successor_end != splice_end
                || bridge_link.splice.successor_len() != current_count
                || bridge_link.splice.retained_rows()
                    != u64::try_from(replacement.len())
                        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            verify_serialized_strand_rows_in_txn(
                tx,
                id,
                &row.parent_strand,
                splice_start,
                &replacement,
            )?;
            replay.replace_serialized_range(
                row.parent_strand.clone(),
                splice_start,
                splice_end,
                &replacement,
            )?;
        } else if row.parent_strand != current_strand {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        verify_serialized_strand_rows_in_txn(
            tx,
            id,
            &row.parent_strand,
            current_count,
            &parent_suffix,
        )?;
        replay.append_serialized_rows(&row.parent_strand, &parent_suffix)?;
        if let Some(parent_link) = links.get(row.parent_strand.as_str()) {
            verify_linked_strand_physical_shape_in_txn(
                tx,
                id,
                &row.parent_strand,
                parent_link,
                parent_count,
            )?;
        }

        let (selection_start, selection_end) = row.commit.selection.bounds();
        let selection_start =
            u64::try_from(selection_start).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let selection_end =
            u64::try_from(selection_end).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let rewrite_at = u64::try_from(edge.rewrite().at())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let replacement = serialized_messages_for_lineage_replay(id, edge.rewrite().replacement())?;
        let replacement_len = u64::try_from(replacement.len())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let child_link = links
            .get(row.strand.as_str())
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        let expected_child = TranscriptStrandId::from_rewrite_occurrence(&row.commit);
        if row.strand != expected_child
            || row.strand == row.parent_strand
            || rewrite_at != selection_start
            || child_link.successor != row.parent_strand
            || !child_link.splice.is_well_formed()
            || child_link.splice.strand_len != messages_after
            || child_link.splice.successor_len() != messages_before
            || child_link.splice.splice_start != selection_start
            || child_link.splice.successor_end != selection_end
            || child_link.splice.retained_rows() != replacement_len
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        verify_serialized_strand_rows_in_txn(
            tx,
            id,
            &row.strand,
            child_link.splice.splice_start,
            &replacement,
        )?;
        replay.apply_rewrite_edge(row.strand.clone(), &edge)?;
        current_strand = row.strand.clone();
        current_count = messages_after;
        final_replayed_endpoint = Some(messages_after);
    }

    if rewrite_prefix != head.rewrite_prefix
        || current_strand != head.strand
        || current_count > head.message_count
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    // The head's rows after the last replayed edge. The history replay read
    // the rows of the head's strand after its graph's final endpoint in this
    // transaction: where the lineage replay stands at that endpoint, they
    // are these rows.
    let (tail, verified_tail) = match history_tail {
        Some(HistoryLiveTail { base, rows }) if base == current_count => (rows, history.as_ref()),
        _ => (
            strand_row_bytes_in_txn(tx, id, &head.strand, current_count..head.message_count)?,
            None,
        ),
    };
    match links.get(head.strand.as_str()) {
        Some(link) => {
            if final_replayed_endpoint.is_some_and(|endpoint| link.splice.strand_len != endpoint) {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            if matches!(owner, HeadMetadataProjectionOwner::PhysicalHead) {
                verify_linked_strand_physical_shape_in_txn(
                    tx,
                    id,
                    &head.strand,
                    link,
                    head.message_count,
                )?;
            }
        }
        None => {
            if final_replayed_endpoint.is_some()
                || (matches!(owner, HeadMetadataProjectionOwner::PhysicalHead)
                    && (materialized_row_count_in_txn(tx, id, &head.strand)? != head.message_count
                        || physical_row_extent_in_txn(tx, id, &head.strand)? != head.message_count))
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
        }
    }
    let lineage = match verified_tail {
        Some(bound) => {
            let lineage = replay.finish_with_verified_live_tail(head, bound)?;
            #[cfg(test)]
            read_tally::add(|tally| tally.verified_tail_rows += tail.len() as u64);
            lineage
        }
        None => {
            // Includes released anchors that already sealed part of the
            // final edge's tail, so the two extensions start at different rows.
            replay.append_serialized_rows(&head.strand, &tail)?;
            replay.finish(head)?
        }
    };
    let anchor_is_current = head_has_current_row_lineage_anchor(head)?;
    let inline =
        anchor_is_current && head.rewrite_count == 0 && head.realtime_event_prefix.is_none();
    // The lineage decoder recomputes the head token. Keep the flat decoder
    // when that would serialize arbitrary inline metadata or routing history.
    let verify_flat_rows =
        inline && (!head.metadata.is_empty() || !head.model_routing_control.is_empty());
    // A rewrite-free inline head must also bind its operation prefix to
    // the physical bytes. A current anchor supplies exactly the rows hashed
    // above, and its operation prefix equals the head's prefix.
    if inline && !verify_flat_rows && &observed_anchor != anchor.prefix() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let serialized_rows = if anchor_is_current {
        anchor_rows
    } else if let Some(endpoint) = final_replayed_endpoint {
        // The last replayed edge ends at the verified link's strand_len.
        // Resolving beyond it would read exactly the direct tail already
        // fetched in this transaction and checked by the lineage replay.
        let mut rows = resolve_strand_bytes_in_txn(tx, id, &head.strand, 0..endpoint, &links)?;
        rows.extend(tail);
        rows
    } else if !links.contains_key(head.strand.as_str()) {
        // No rewrite follows the anchor, so the head's strand is the
        // anchor's, and it has no overlay link, so it owns every one of its
        // rows. Resolving it from its first row would be one range read of
        // that strand; the anchor's rows and the tail above are the same
        // read in two parts, made in this transaction, so they are the
        // head's rows. What follows verifies them as it verifies resolved
        // rows.
        let mut rows = anchor_rows;
        rows.extend(tail);
        rows
    } else {
        resolve_strand_bytes_in_txn(tx, id, &head.strand, 0..head.message_count, &links)?
    };
    tracing::trace!(
        session_id = %id,
        pre_anchor_rewrite_count = anchor.rewrite_count(),
        decoded_rewrite_count,
        loaded_link_row_count = links.len(),
        "verified HeadCanonical rows from bounded lineage anchor"
    );
    Ok(ReplayedHeadCanonicalRows {
        serialized_rows,
        lineage,
        history,
        verify_flat_rows,
        #[cfg(test)]
        decoded_rewrite_count,
        #[cfg(test)]
        loaded_link_row_count: links.len(),
    })
}

fn verify_head_canonical_with_metadata_owner_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    owner: HeadMetadataProjectionOwner,
) -> Result<meerkat_core::VerifiedSessionHeadMaterialization, SessionStoreError> {
    #[cfg(test)]
    read_tally::add(|tally| tally.verifications += 1);
    let mut head = head.clone();
    attach_head_metadata_projection(tx, &mut head, owner)?;
    let ReplayedHeadCanonicalRows {
        serialized_rows,
        lineage,
        history,
        verify_flat_rows,
        ..
    } = replay_head_canonical_rows_in_txn(tx, &head, owner)?;
    let verified = match head.realtime_event_prefix.as_ref() {
        Some(realtime) => {
            let realtime = load_verified_component_sequence_in_txn(tx, realtime)?;
            head.verify_serialized_rows_with_component_sequences_and_lineage(
                serialized_rows,
                realtime,
                lineage,
            )
        }
        None if verify_flat_rows => head.verify_serialized_rows(serialized_rows),
        None => head.verify_serialized_rows_with_lineage(serialized_rows, lineage),
    }?;
    verified.with_validated_transcript_history(history)
}

/// Independently replay the retained runtime boundary and physical head.
///
/// A rewrite may replace the middle of the transcript or shrink it, so the
/// boundary is not necessarily a flat prefix of the physical document.
/// Recovery instead proves both exact heads from their own anchors, proves the
/// physical rewrite occurrence prefix descends from the boundary, and then
/// installs the independently verified boundary row token on the physical
/// materialization for the runtime handoff.
#[doc(hidden)]
pub fn verify_physical_head_retains_boundary_prefix_for_runtime_in_txn(
    tx: &Transaction<'_>,
    boundary_head: &SessionHead,
    physical_head: &SessionHead,
) -> Result<meerkat_core::VerifiedSessionHeadMaterialization, SessionStoreError> {
    verify_physical_head_retains_boundary_prefix_in_txn(tx, boundary_head, None, physical_head)
}

/// [`verify_physical_head_retains_boundary_prefix_for_runtime_in_txn`] for a
/// caller that verified `boundary_head` in this transaction already:
/// `boundary` is what [`verify_runtime_boundary_head_canonical_in_txn`]
/// answered for it, and the boundary is not verified a second time. Every
/// other check is the same, the comparison of the boundary's verified row
/// prefix with the head's included.
///
/// A verification of another head in the boundary's place is refused. The
/// function can tell no more than that: a verification of the same head made
/// in another transaction, or made of it as the physical head, carries the
/// same commitments. The caller owes both, by handing in what
/// [`verify_runtime_boundary_head_canonical_in_txn`] answered in `tx`.
#[doc(hidden)]
pub fn verify_physical_head_retains_verified_boundary_prefix_for_runtime_in_txn(
    tx: &Transaction<'_>,
    boundary_head: &SessionHead,
    boundary: &meerkat_core::VerifiedSessionHeadMaterialization,
    physical_head: &SessionHead,
) -> Result<meerkat_core::VerifiedSessionHeadMaterialization, SessionStoreError> {
    verify_physical_head_retains_boundary_prefix_in_txn(
        tx,
        boundary_head,
        Some(boundary),
        physical_head,
    )
}

/// Whether `verified` is a verification of `head`: the same session, strand,
/// counts and exact row, rewrite and graph commitments. A verification
/// attaches the head's metadata projection to its own copy of the head, so
/// the two are compared by what the store authenticates of the transcript.
fn verification_is_of_head(
    verified: &meerkat_core::VerifiedSessionHeadMaterialization,
    head: &SessionHead,
) -> bool {
    let of = verified.head();
    of.id == head.id
        && of.strand == head.strand
        && of.head_revision == head.head_revision
        && of.message_count == head.message_count
        && of.message_row_prefix == head.message_row_prefix
        && of.rewrite_count == head.rewrite_count
        && of.rewrite_prefix == head.rewrite_prefix
        && of.graph_prefix == head.graph_prefix
}

fn verify_physical_head_retains_boundary_prefix_in_txn(
    tx: &Transaction<'_>,
    boundary_head: &SessionHead,
    verified_boundary: Option<&meerkat_core::VerifiedSessionHeadMaterialization>,
    physical_head: &SessionHead,
) -> Result<meerkat_core::VerifiedSessionHeadMaterialization, SessionStoreError> {
    if boundary_head.id != physical_head.id
        || boundary_head.restored_session_version()? != physical_head.restored_session_version()?
        || boundary_head.created_at != physical_head.created_at
    {
        return Err(SessionStoreError::Corrupted(physical_head.id.clone()));
    }
    let expected_boundary_prefix = boundary_head.message_row_prefix.as_ref().ok_or_else(|| {
        SessionStoreError::InvalidTranscriptRewrite {
            id: boundary_head.id.clone(),
            reason: "runtime boundary has no exact message-row prefix authority".to_string(),
        }
    })?;
    verify_head_rewrite_prefix_descent_in_txn(tx, boundary_head, physical_head)?;
    let verified_here;
    let boundary = match verified_boundary {
        Some(boundary) => {
            if !verification_is_of_head(boundary, boundary_head) {
                return Err(SessionStoreError::Internal(format!(
                    "session {}: the verification handed in for the runtime boundary is of \
                     another head",
                    boundary_head.id
                )));
            }
            boundary
        }
        None => {
            verified_here = verify_head_canonical_with_metadata_owner_in_txn(
                tx,
                boundary_head,
                HeadMetadataProjectionOwner::RuntimeBoundary,
            )?;
            &verified_here
        }
    };
    if boundary
        .exact_row_prefix_at(boundary_head.message_count)
        .as_ref()
        != Some(expected_boundary_prefix)
    {
        return Err(SessionStoreError::Corrupted(boundary_head.id.clone()));
    }
    let physical = verify_head_canonical_with_metadata_owner_in_txn(
        tx,
        physical_head,
        HeadMetadataProjectionOwner::PhysicalHead,
    )?;
    physical.with_verified_ancestor_row_prefix(expected_boundary_prefix.clone())
}

/// What the store proved about a physical head that carries transcript
/// rewrite occurrences its runtime boundary does not.
///
/// Only [`verify_physical_head_rewrite_descent_for_runtime_in_txn`] mints
/// one, so a recovery source can take its relation from this proof and from
/// nowhere else.
#[doc(hidden)]
#[derive(Debug)]
pub struct HeadCanonicalRewriteDescent {
    physical: meerkat_core::VerifiedSessionHeadMaterialization,
    verdict: RewriteDescentVerdict,
}

/// The store's verdict on a rewritten physical head's descent.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewriteDescentVerdict {
    /// The physical head descends from the boundary through store-proven
    /// rewrite occurrences. The rows the run wrote after its final rewrite
    /// start at `live_tail_base`.
    Proven { live_tail_base: u64 },
    /// The physical head verifies on its own, but nothing proves it descends
    /// from the boundary.
    Unproven { reason: String },
}

impl HeadCanonicalRewriteDescent {
    #[must_use]
    pub fn verdict(&self) -> &RewriteDescentVerdict {
        &self.verdict
    }

    /// The physical head's materialization, verified on its own lineage,
    /// and the verdict on its descent.
    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        meerkat_core::VerifiedSessionHeadMaterialization,
        RewriteDescentVerdict,
    ) {
        (self.physical, self.verdict)
    }
}

/// Prove that a physical head carrying more rewrite occurrences than its
/// runtime boundary descends from that boundary.
///
/// A rewrite replaces rows, so the boundary is no row prefix of the physical
/// transcript; [`verify_physical_head_retains_boundary_prefix_for_runtime_in_txn`]
/// refuses such a head. Here the physical head is verified on its own
/// lineage, its persisted rewrite rows must bridge the boundary's rewrite
/// prefix to its own (so the boundary must not predate the retention cut),
/// and its replayed graph must hold the boundary's rewrite and graph prefix
/// and advance its first post-boundary occurrence from the boundary's exact
/// rows ([`meerkat_core::session_store::prove_rewrite_descent_from_boundary`]).
/// Store failures are errors; evidence that does not prove the descent is
/// [`RewriteDescentVerdict::Unproven`].
#[doc(hidden)]
pub fn verify_physical_head_rewrite_descent_for_runtime_in_txn(
    tx: &Transaction<'_>,
    boundary_head: &SessionHead,
    physical_head: &SessionHead,
) -> Result<HeadCanonicalRewriteDescent, SessionStoreError> {
    if boundary_head.id != physical_head.id
        || boundary_head.restored_session_version()? != physical_head.restored_session_version()?
        || boundary_head.created_at != physical_head.created_at
    {
        return Err(SessionStoreError::Corrupted(physical_head.id.clone()));
    }
    let physical = verify_head_canonical_with_metadata_owner_in_txn(
        tx,
        physical_head,
        HeadMetadataProjectionOwner::PhysicalHead,
    )?;
    let unproven = |physical, error: SessionStoreError| match error {
        SessionStoreError::Io(_) | SessionStoreError::Internal(_) => Err(error),
        error => Ok(HeadCanonicalRewriteDescent {
            physical,
            verdict: RewriteDescentVerdict::Unproven {
                reason: error.to_string(),
            },
        }),
    };
    if let Err(error) = verify_head_rewrite_prefix_descent_in_txn(tx, boundary_head, physical_head)
    {
        return unproven(physical, error);
    }
    let Some(replayed) = replay_head_canonical_history_in_txn(tx, physical_head)? else {
        return unproven(
            physical,
            SessionStoreError::InvalidTranscriptRewrite {
                id: physical_head.id.clone(),
                reason: "physical head carries no rewrite graph".to_string(),
            },
        );
    };
    match meerkat_core::session_store::prove_rewrite_descent_from_boundary(
        boundary_head,
        physical_head,
        replayed.history(),
    ) {
        Ok(live_tail_base) => Ok(HeadCanonicalRewriteDescent {
            physical,
            verdict: RewriteDescentVerdict::Proven { live_tail_base },
        }),
        Err(error) => unproven(physical, error),
    }
}

fn activation_boundary_strand_and_prove_rewrite_descent_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    boundary_rewrite_prefix: &TranscriptRewritePrefixAccumulator,
    physical_head: &SessionHead,
) -> Result<(TranscriptStrandId, u64), SessionStoreError> {
    if physical_head.rewrite_prefix.occurrence_count() != physical_head.rewrite_count {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: format!(
                "physical head rewrite-prefix authority covers {} commits but rewrite_count is {}",
                physical_head.rewrite_prefix.occurrence_count(),
                physical_head.rewrite_count
            ),
        });
    }
    let boundary_rewrite_count = boundary_rewrite_prefix.occurrence_count();
    if boundary_rewrite_count > physical_head.rewrite_count {
        return Err(SessionStoreError::TranscriptContinuityViolation {
            id: id.clone(),
            previous_revision: boundary_rewrite_prefix.digest().to_string(),
            incoming_revision: physical_head.rewrite_prefix.digest().to_string(),
            reason: format!(
                "physical head rewrite generation {} precedes frozen runtime boundary generation {boundary_rewrite_count}",
                physical_head.rewrite_count
            ),
        });
    }

    refuse_rows_below_retention_cut_in_txn(tx, id, boundary_rewrite_count)?;
    let tail = indexed_rewrite_rows_range_in_txn(
        tx,
        id,
        boundary_rewrite_count,
        physical_head.rewrite_count,
    )?;
    let expected_tail_len = physical_head
        .rewrite_count
        .checked_sub(boundary_rewrite_count)
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if u64::try_from(tail.len()).ok() != Some(expected_tail_len) {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }

    let mut observed_physical_prefix = boundary_rewrite_prefix.clone();
    for (offset, (rewrite_idx, row)) in tail.iter().enumerate() {
        let expected_idx = boundary_rewrite_count
            .checked_add(
                u64::try_from(offset).map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            )
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if *rewrite_idx != expected_idx {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        observed_physical_prefix = observed_physical_prefix
            .extend(&row.commit)
            .map_err(SessionStoreError::from)?;
    }
    if observed_physical_prefix != physical_head.rewrite_prefix {
        return Err(SessionStoreError::TranscriptContinuityViolation {
            id: id.clone(),
            previous_revision: boundary_rewrite_prefix.digest().to_string(),
            incoming_revision: physical_head.rewrite_prefix.digest().to_string(),
            reason:
                "physical head rewrite-prefix authority is not an exact descendant of the frozen runtime boundary"
                    .to_string(),
        });
    }

    // With no intervening rewrite, A is an ordinary message prefix of H's
    // live strand. With a rewrite tail, the first persisted edge owns the
    // exact pre-rewrite parent strand; that retained strand, not H's possibly
    // compacted live strand, is the row authority for A.
    Ok(match tail.first() {
        Some((_idx, first)) => (first.parent_strand.clone(), first.parent_len),
        None => (physical_head.strand.clone(), physical_head.message_count),
    })
}

/// Derive a retained runtime-boundary head from a verified frozen Session and
/// the exact retained rows proved by the current physical head's lineage.
///
/// Explicit WholeBlob-to-HeadCanonical activation uses this after canonical
/// session conversion, before ordinary service is admitted. The returned head
/// is not installed as the physical head: it is the small A authority retained
/// by RuntimeStore while H may already be a newer intra-turn append or rewrite.
#[doc(hidden)]
pub fn derive_runtime_boundary_head_for_activation_in_txn(
    tx: &Transaction<'_>,
    session: &Session,
    boundary_rewrite_prefix: &TranscriptRewritePrefixAccumulator,
    physical_head: &SessionHead,
) -> Result<SessionHead, SessionStoreError> {
    if session.id() != &physical_head.id
        || session.version() != physical_head.restored_session_version()?
        || session.created_at() != physical_head.created_at
    {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: session.id().clone(),
            reason: "frozen runtime boundary does not share the physical head's immutable envelope"
                .to_string(),
        });
    }
    let boundary_count = session.messages().len() as u64;
    let (boundary_strand, retained_boundary_range) =
        activation_boundary_strand_and_prove_rewrite_descent_in_txn(
            tx,
            session.id(),
            boundary_rewrite_prefix,
            physical_head,
        )?;
    if boundary_count > retained_boundary_range {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: session.id().clone(),
            reason: format!(
                "frozen runtime boundary contains {boundary_count} messages but its retained physical strand covers only {retained_boundary_range}"
            ),
        });
    }
    let links = strand_links_in_txn(tx, session.id())?;
    validate_strand_links_acyclic(session.id(), &links)?;
    let serialized_prefix = resolve_strand_bytes_in_txn(
        tx,
        session.id(),
        &boundary_strand,
        0..boundary_count,
        &links,
    )?;
    let decoded_prefix = serialized_prefix
        .iter()
        .map(|bytes| {
            serde_json::from_slice::<Message>(bytes)
                .map_err(|_| SessionStoreError::Corrupted(session.id().clone()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if decoded_prefix.as_slice() != session.messages() {
        return Err(SessionStoreError::TranscriptContinuityViolation {
            id: session.id().clone(),
            previous_revision: session
                .transcript_content_digest()
                .map_err(SessionStoreError::from)?,
            incoming_revision: transcript_messages_digest(&decoded_prefix)
                .map_err(SessionStoreError::from)?,
            reason:
                "physical canonical rows do not retain the frozen runtime boundary's exact typed prefix"
                    .to_string(),
        });
    }
    let exact_prefix =
        SessionMessageRowPrefixAccumulator::from_serialized_rows(&serialized_prefix)?;
    let derived = SessionHead::from_session_with_proved_storage_authority(
        session,
        boundary_strand,
        boundary_rewrite_prefix.clone(),
        exact_prefix,
    )?;
    runtime_boundary_in_physical_row_lineage_in_txn(tx, derived, physical_head)
}

/// A runtime boundary that is the physical head itself, in the head's own
/// row-lineage form.
///
/// Activation derives the boundary's message-row prefix flat, from the rows
/// it retains. The physical head commits to the same rows by operation
/// lineage instead: a splice is framed differently from an append, so once
/// the transcript was rewritten the two commitments differ for the same
/// rows, and with them the two heads' CAS tokens. A runtime authority holding
/// the flat form then names a head the store never wrote, and the first
/// mutation checked against it is refused.
///
/// When `boundary` covers the physical head's whole live strand and differs
/// from it only in that row commitment (every other field and, after the
/// swap, the CAS token equal), this returns the physical head's form, once
/// both commitments are proved over the head's rows: `boundary`'s flat
/// prefix is the flat commitment of those rows, and the store's own replay
/// verifies the head (its anchor's rows reproduce the anchor's flat
/// commitment, and the transitions after it reproduce the head's lineage).
/// Any other boundary is returned unchanged, so a boundary older than the
/// physical head (a tail of appends or rewrites) never takes the head's
/// token.
#[doc(hidden)]
pub fn runtime_boundary_in_physical_row_lineage_in_txn(
    tx: &Transaction<'_>,
    boundary: SessionHead,
    physical_head: &SessionHead,
) -> Result<SessionHead, SessionStoreError> {
    if physical_head.row_lineage_anchor.is_none()
        || boundary.message_row_prefix == physical_head.message_row_prefix
        || boundary.strand != physical_head.strand
        || boundary.message_count != physical_head.message_count
    {
        return Ok(boundary);
    }
    let mut lineage_form = boundary.clone();
    lineage_form
        .message_row_prefix
        .clone_from(&physical_head.message_row_prefix);
    lineage_form
        .row_lineage_anchor
        .clone_from(&physical_head.row_lineage_anchor);
    if lineage_form != *physical_head
        || session_head_cas_token(&lineage_form)? != session_head_cas_token(physical_head)?
    {
        return Ok(boundary);
    }
    let links = strand_links_in_txn(tx, &physical_head.id)?;
    validate_strand_links_acyclic(&physical_head.id, &links)?;
    let rows = resolve_strand_bytes_in_txn(
        tx,
        &physical_head.id,
        &physical_head.strand,
        0..physical_head.message_count,
        &links,
    )?;
    let flat_prefix = SessionMessageRowPrefixAccumulator::from_serialized_rows(&rows)?;
    if boundary.message_row_prefix.as_ref() != Some(&flat_prefix) {
        return Ok(boundary);
    }
    verify_physical_head_canonical_in_txn(tx, physical_head)?;
    Ok(lineage_form)
}

/// The session a legacy blob row holds for `id` while this store has no
/// head row for it: the session the next head-canonical write (a runtime
/// activation's included) migrates. `None` once it is migrated, or when
/// there is no blob row. It borrows the caller's transaction and writes
/// nothing.
#[doc(hidden)]
pub fn unmigrated_legacy_blob_session_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<Option<Session>, SessionStoreError> {
    if head_row_in_txn(tx, id)?.is_some() {
        return Ok(None);
    }
    load_session_snapshot_in_txn(tx, id).map_err(into_session_store_error)
}

/// One-time blob-to-head conversion seam for the co-tenant runtime store.
///
/// This is intentionally hidden from generated documentation: ordinary
/// head-canonical boundaries must call
/// [`apply_prepared_head_canonical_mutation_in_txn`] and remain bounded.
/// The runtime may call this only from its explicit activation transaction,
/// and the session store may call it from its ledgered authority crossing,
/// after fencing the exact current authority and proving the released 0.8.10
/// source head. It borrows the caller's transaction and neither opens nor
/// commits one.
#[doc(hidden)]
pub fn ensure_head_canonical_for_runtime_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<Option<(SessionHead, String)>, SessionStoreError> {
    ensure_head_canonical_for_runtime_with_staged_images_in_txn(tx, id, None)
}

/// [`ensure_head_canonical_for_runtime_in_txn`] for an activation whose
/// media stage stored the images a legacy blob row holds inline: a legacy
/// blob migrated here lays out its session with those images as the blob
/// references in `staged_images`, and refuses typed, writing nothing, when it
/// holds an image the stage did not store. `None` is the plain seam.
#[doc(hidden)]
pub fn ensure_head_canonical_for_runtime_with_staged_images_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    staged_images: Option<&BTreeSet<meerkat_core::BlobId>>,
) -> Result<Option<(SessionHead, String)>, SessionStoreError> {
    let Some((head, token)) =
        ensure_head_canonical_for_write_with_staged_images_in_txn(tx, id, staged_images)?
    else {
        return Ok(None);
    };
    if head.realtime_event_prefix.is_some() {
        return Ok(Some((head, token)));
    }
    let mut session = verify_physical_head_canonical_in_txn(tx, &head)?
        .session()
        .as_ref()
        .clone();
    activate_realtime_component_in_txn(tx, &mut session)?;
    let message_row_prefix = head
        .message_row_prefix
        .clone()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let upgraded = SessionHead::from_session_with_proved_storage_authority(
        &session,
        head.strand.clone(),
        head.rewrite_prefix.clone(),
        message_row_prefix,
    )?;
    let upgraded_token = session_head_cas_token(&upgraded)?;
    reconcile_head_metadata_transition_in_txn(
        tx,
        Some(&head),
        Some(&token),
        &upgraded,
        &upgraded_token,
    )?;
    let upgraded_token = write_head_row_only_in_txn(tx, &upgraded)?;
    Ok(Some((upgraded, upgraded_token)))
}

/// One-time seeding seam for a standalone WholeBlob runtime database.
///
/// A runtime database that never shared its file with a session store holds
/// WholeBlob bodies and no physical session. The runtime's explicit
/// standalone conversion calls this, for a session this store holds no row
/// for, inside the transaction that installs the session's HeadCanonical
/// authority and completes its activation receipt, after it verified
/// `session` as the exact store-issued WholeBlob body. The body is laid out
/// as this store's physical session through the same one-time full-history
/// layout as a released blob, and the head comes back exactly as
/// [`ensure_head_canonical_for_runtime_in_txn`] returns it. The runtime
/// seeds only while this store holds no session beyond the ones its completed
/// activations own, which it reads with [`held_session_ids_in_txn`] in the
/// same transaction. The seam refuses
/// ([`SessionStoreError::Internal`]: the caller seeds only a session this
/// store holds no row for) when this store already holds a head or blob row
/// for the session, and it neither opens nor commits a transaction.
#[doc(hidden)]
pub fn seed_head_canonical_for_runtime_in_txn(
    tx: &Transaction<'_>,
    session: &Session,
) -> Result<(SessionHead, String), SessionStoreError> {
    let id = session.id();
    if head_row_in_txn(tx, id)?.is_some()
        || load_session_snapshot_in_txn(tx, id)
            .map_err(into_session_store_error)?
            .is_some()
    {
        return Err(SessionStoreError::Internal(format!(
            "seeding session {id} requires a co-tenant session store that holds no row for it"
        )));
    }
    lay_out_blob_session_in_txn(tx, id, session)?;
    ensure_head_canonical_for_runtime_in_txn(tx, id)?
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))
}

/// Lay out `session` as [`seed_head_canonical_for_runtime_in_txn`] would,
/// and write nothing.
///
/// The runtime's standalone WholeBlob conversion checks every body it would
/// seed with this before it pins its file, so a body this store cannot lay
/// out refuses while the file is still the WholeBlob database it was.
#[doc(hidden)]
pub fn check_runtime_seed_layout(session: &Session) -> Result<(), SessionStoreError> {
    retained_layout_for_blob_session(session).map(|_| ())
}

/// Every session this store holds, as a head row or a legacy blob row, read
/// inside the caller's transaction, which it neither opens nor commits.
///
/// The runtime's standalone WholeBlob conversion reads it in the transaction
/// that would seed a session through
/// [`seed_head_canonical_for_runtime_in_txn`], and seeds only while every
/// session named here belongs to one of its completed activations.
#[doc(hidden)]
pub fn held_session_ids_in_txn(
    tx: &Transaction<'_>,
) -> Result<BTreeSet<SessionId>, SessionStoreError> {
    let mut statement = tx
        .prepare("SELECT session_id FROM session_heads UNION SELECT session_id FROM sessions")
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let raw_ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    raw_ids
        .into_iter()
        .map(|raw| parse_session_id(raw).map_err(into_session_store_error))
        .collect()
}

/// Cross one persisted SQLite HeadCanonical representation and return the
/// trusted-backend authority assertion proved in this same transaction.
///
/// Classification observes both the compact head and the out-of-line rewrite
/// edges before conversion. The returned variant is constructed only after a
/// full replay of every row and sidecar named by the successor head. The caller
/// owns commit, so any verification or construction failure rolls the entire
/// crossing back.
fn cross_head_canonical_authority_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    staged_images: Option<&BTreeSet<meerkat_core::BlobId>>,
) -> Result<HeadCanonicalAuthorityCrossing, SessionStoreError> {
    let source_was_current = match head_row_in_txn(tx, id)? {
        Some((source_head, source_token)) => {
            if source_head.id != *id || session_head_cas_token(&source_head)? != source_token {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            let replay_start = source_head
                .row_lineage_anchor
                .as_ref()
                .map_or(0, |anchor| anchor.rewrite_count());
            let missing_graph_edge = post_anchor_rewrite_graph_edge_is_missing_in_txn(
                tx,
                id,
                replay_start,
                source_head.rewrite_count,
            )?;
            source_head.message_row_prefix.is_some()
                && source_head.row_lineage_anchor.is_some()
                && source_head.realtime_event_prefix.is_some()
                && source_head.metadata_identity().is_some()
                && !missing_graph_edge
        }
        // A structurally current database may still contain a sparse legacy
        // blob row because v2 DDL did not backfill physical heads. Enter the
        // existing exact blob-to-head conversion seam before classifying the
        // identity as absent/not-applicable.
        None => false,
    };

    let Some((head, stored_token)) =
        ensure_head_canonical_for_runtime_with_staged_images_in_txn(tx, id, staged_images)?
    else {
        return Ok(HeadCanonicalAuthorityCrossing::NotApplicable);
    };
    let (published_head, published_token) =
        head_row_in_txn(tx, id)?.ok_or_else(|| SessionStoreError::NotFound(id.clone()))?;
    if head.id != *id
        || published_head.id != *id
        || published_token != stored_token
        || session_head_cas_token(&head)? != published_token
        || session_head_cas_token(&published_head)? != published_token
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let verified = verify_physical_head_canonical_in_txn(tx, &published_head)?;
    if source_was_current {
        HeadCanonicalAuthorityCrossing::already_current(verified, published_token)
    } else {
        HeadCanonicalAuthorityCrossing::converted(verified, published_token)
    }
}

/// Every session this store holds only as a legacy blob row (no head row
/// yet), as its blob row holds it, in session id order. Reads only.
fn unmigrated_legacy_blob_sessions_in_txn(
    tx: &Transaction<'_>,
) -> Result<Vec<Session>, SessionStoreError> {
    let raw_ids = {
        let mut statement = tx
            .prepare(
                r"
                SELECT session_id FROM sessions
                WHERE session_id NOT IN (SELECT session_id FROM session_heads)
                ORDER BY session_id ASC
                ",
            )
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?
    };
    let mut sessions = Vec::with_capacity(raw_ids.len());
    for raw_id in raw_ids {
        let id = parse_session_id(raw_id).map_err(into_session_store_error)?;
        if let Some(session) = unmigrated_legacy_blob_session_in_txn(tx, &id)? {
            sessions.push(session);
        }
    }
    Ok(sessions)
}

fn activate_head_canonical_store_in_txn(
    tx: &Transaction<'_>,
    staged_images: Option<&BTreeSet<meerkat_core::BlobId>>,
) -> Result<HeadCanonicalStoreActivation, SessionStoreError> {
    let raw_ids = {
        let mut statement = tx
            .prepare(
                r"
                SELECT session_id FROM session_heads
                UNION
                SELECT session_id FROM sessions
                ORDER BY session_id ASC
                ",
            )
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?
    };
    let mut crossings = Vec::with_capacity(raw_ids.len());
    for raw_id in raw_ids {
        let id = parse_session_id(raw_id).map_err(into_session_store_error)?;
        let crossing = cross_head_canonical_authority_in_txn(tx, &id, staged_images)?;
        if matches!(crossing, HeadCanonicalAuthorityCrossing::NotApplicable) {
            return Err(SessionStoreError::InvalidTranscriptRewrite {
                id,
                reason: "physical session cannot cross into HeadCanonical authority".to_string(),
            });
        }
        crossings.push(crossing);
    }
    Ok(HeadCanonicalStoreActivation::Activated(crossings))
}

/// Result of applying one sealed ordinary head-canonical mutation.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadCanonicalMutationApplyOutcome {
    /// The exact predecessor was current and the mutation was installed.
    Applied,
    /// The exact successor was already current; no rows were written.
    AlreadyApplied,
}

fn prepared_head_conflict(
    mutation: &PreparedHeadCanonicalMutation,
    actual: impl Into<String>,
) -> SessionStoreError {
    let expected = match mutation.predecessor_head_token() {
        Some(token) => token.to_string(),
        None => "absent canonical head".to_string(),
    };
    SessionStoreError::TranscriptRevisionConflict {
        id: mutation.session_id().clone(),
        expected,
        actual: actual.into(),
    }
}

fn point_check_materialized_append_boundary_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalMutation,
) -> Result<(), SessionStoreError> {
    let id = mutation.session_id();
    let strand = mutation.strand();
    let base_seq = mutation.base_seq();
    let predecessor_lineage = match mutation.predecessor_head() {
        Some(predecessor) => {
            let canonical_token = session_head_cas_token(predecessor)?;
            if &predecessor.id != id
                || &predecessor.strand != strand
                || predecessor.message_count != base_seq
                || mutation.predecessor_head_token() != Some(canonical_token.as_str())
            {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            predecessor
                .message_row_prefix
                .as_ref()
                .filter(|lineage| lineage.row_count() == base_seq)
                .cloned()
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?
        }
        None if matches!(mutation.expected_cas(), SessionHeadCas::Create)
            && strand == &TranscriptStrandId::root()
            && base_seq == 0 =>
        {
            SessionMessageRowPrefixAccumulator::empty()
        }
        None => return Err(SessionStoreError::Corrupted(id.clone())),
    };
    let successor_lineage = predecessor_lineage
        .extend_serialized_rows(mutation.serialized_suffix())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    if mutation.successor_head().message_row_prefix.as_ref() != Some(&successor_lineage) {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }

    let physical_extent = physical_row_extent_in_txn(tx, id, strand)?;
    let link = strand_link_in_txn(tx, id, strand)?;
    if mutation.predecessor_head().is_none() && link.is_some() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let logical_len = match link {
        Some(link) => link.splice.strand_len.max(physical_extent),
        None => physical_extent,
    };
    if logical_len != base_seq {
        return Err(SessionStoreError::TranscriptContinuityViolation {
            id: id.clone(),
            previous_revision: format!("strand:{strand} logical-rows:{logical_len}"),
            incoming_revision: format!("append-base-seq:{base_seq}"),
            reason: "ordinary append base does not equal the exact logical strand tip".to_string(),
        });
    }
    let successor_count = i64::try_from(mutation.successor_head().message_count)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let trailing_row = tx
        .query_row(
            "SELECT seq FROM session_strand_messages
             WHERE session_id = ?1 AND strand = ?2 AND seq >= ?3
             ORDER BY seq ASC
             LIMIT 1",
            params![id.to_string(), strand.as_str(), successor_count],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    if let Some(existing_seq) = trailing_row {
        return Err(SessionStoreError::TranscriptContinuityViolation {
            id: id.clone(),
            previous_revision: format!("strand:{strand} trailing-seq:{existing_seq}"),
            incoming_revision: format!(
                "prepared-successor-count:{}",
                mutation.successor_head().message_count
            ),
            reason: "ordinary append cannot retract unadopted rows beyond its exact successor"
                .to_string(),
        });
    }
    Ok(())
}

fn reconcile_prepared_suffix_rows_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalMutation,
) -> Result<(), SessionStoreError> {
    let id = mutation.session_id();
    let strand = mutation.strand();
    let start =
        i64::try_from(mutation.base_seq()).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let end = i64::try_from(mutation.successor_head().message_count)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let mut statement = tx
        .prepare(
            "SELECT seq, message_json FROM session_strand_messages
             WHERE session_id = ?1 AND strand = ?2 AND seq >= ?3 AND seq < ?4
             ORDER BY seq ASC",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let existing_rows = statement
        .query_map(
            params![id.to_string(), strand.as_str(), start, end],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                ))
            },
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    drop(statement);

    let created_at_ms = now_millis();
    let mut existing = existing_rows.into_iter().peekable();
    for (offset, expected_bytes) in mutation.serialized_suffix().iter().enumerate() {
        let offset = u64::try_from(offset).map_err(|_| {
            SessionStoreError::Internal(format!(
                "session {id} ordinary suffix exceeds the durable u64 row range"
            ))
        })?;
        let expected_seq = mutation.base_seq().checked_add(offset).ok_or_else(|| {
            SessionStoreError::Internal(format!("session {id} ordinary suffix sequence overflow"))
        })?;
        let expected_seq_i64 =
            i64::try_from(expected_seq).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        match existing.peek() {
            Some((stored_seq, stored_bytes)) if *stored_seq == expected_seq_i64 => {
                if stored_bytes.as_slice() != expected_bytes.as_slice() {
                    return Err(SessionStoreError::TranscriptContinuityViolation {
                        id: id.clone(),
                        previous_revision: format!("strand:{strand} seq:{expected_seq}"),
                        incoming_revision: "divergent-bytes".to_string(),
                        reason:
                            "ordinary append encountered different bytes in an immutable suffix row"
                                .to_string(),
                    });
                }
                existing.next();
            }
            Some((stored_seq, _)) if *stored_seq < expected_seq_i64 => {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            _ => {
                tx.execute(
                    "INSERT INTO session_strand_messages
                         (session_id, strand, seq, message_json, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        id.to_string(),
                        strand.as_str(),
                        expected_seq_i64,
                        expected_bytes,
                        created_at_ms
                    ],
                )
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            }
        }
    }
    if existing.next().is_some() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(())
}

fn reconcile_serialized_strand_rows_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    base_seq: u64,
    serialized_rows: &[Vec<u8>],
) -> Result<(), SessionStoreError> {
    let end = base_seq
        .checked_add(u64::try_from(serialized_rows.len()).map_err(|_| {
            SessionStoreError::Internal(format!(
                "session {id} serialized row delta exceeds the durable u64 range"
            ))
        })?)
        .ok_or_else(|| {
            SessionStoreError::Internal(format!(
                "session {id} serialized row delta sequence overflow"
            ))
        })?;
    let start_i64 =
        i64::try_from(base_seq).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let end_i64 = i64::try_from(end).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let mut statement = tx
        .prepare(
            "SELECT seq, message_json FROM session_strand_messages
             WHERE session_id = ?1 AND strand = ?2 AND seq >= ?3 AND seq < ?4
             ORDER BY seq ASC",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let existing = statement
        .query_map(
            params![id.to_string(), strand.as_str(), start_i64, end_i64],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                ))
            },
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    drop(statement);

    let mut existing = existing.into_iter().peekable();
    let created_at_ms = now_millis();
    for (offset, expected_bytes) in serialized_rows.iter().enumerate() {
        let expected_seq = base_seq
            .checked_add(u64::try_from(offset).map_err(|_| {
                SessionStoreError::Internal(format!(
                    "session {id} serialized row offset exceeds u64"
                ))
            })?)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        let expected_seq_i64 =
            i64::try_from(expected_seq).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        match existing.peek() {
            Some((stored_seq, stored_bytes)) if *stored_seq == expected_seq_i64 => {
                if stored_bytes.as_slice() != expected_bytes.as_slice() {
                    return Err(SessionStoreError::TranscriptContinuityViolation {
                        id: id.clone(),
                        previous_revision: format!("strand:{strand} seq:{expected_seq}"),
                        incoming_revision: "divergent-bytes".to_string(),
                        reason: "prepared rewrite encountered different immutable row bytes"
                            .to_string(),
                    });
                }
                existing.next();
            }
            Some((stored_seq, _)) if *stored_seq < expected_seq_i64 => {
                return Err(SessionStoreError::Corrupted(id.clone()));
            }
            _ => {
                tx.execute(
                    "INSERT INTO session_strand_messages
                         (session_id, strand, seq, message_json, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        id.to_string(),
                        strand.as_str(),
                        expected_seq_i64,
                        expected_bytes,
                        created_at_ms
                    ],
                )
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            }
        }
    }
    if existing.next().is_some() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(())
}

fn verify_serialized_strand_rows_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    base_seq: u64,
    serialized_rows: &[Vec<u8>],
) -> Result<(), SessionStoreError> {
    let end = base_seq
        .checked_add(u64::try_from(serialized_rows.len()).map_err(|_| {
            SessionStoreError::Internal(format!(
                "session {id} serialized row delta exceeds the durable u64 range"
            ))
        })?)
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let stored = strand_row_bytes_in_txn(tx, id, strand, base_seq..end)?;
    if stored.as_slice() != serialized_rows {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(())
}

fn verify_prepared_suffix_rows_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalMutation,
    require_current_tip: bool,
) -> Result<(), SessionStoreError> {
    let id = mutation.session_id();
    let strand = mutation.strand();
    let start =
        i64::try_from(mutation.base_seq()).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let end = i64::try_from(mutation.successor_head().message_count)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let mut statement = tx
        .prepare(
            "SELECT seq, message_json FROM session_strand_messages
             WHERE session_id = ?1 AND strand = ?2 AND seq >= ?3 AND seq < ?4
             ORDER BY seq ASC",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let mut rows = statement
        .query(params![id.to_string(), strand.as_str(), start, end])
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    for (offset, expected_bytes) in mutation.serialized_suffix().iter().enumerate() {
        let Some(row) = rows
            .next()
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?
        else {
            return Err(SessionStoreError::Corrupted(id.clone()));
        };
        let stored_seq = row
            .get::<_, i64>(0)
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        let stored_bytes = row
            .get::<_, JsonColumnBytes>(1)
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?
            .into_bytes();
        let offset = u64::try_from(offset).map_err(|_| {
            SessionStoreError::Internal(format!(
                "session {id} ordinary suffix exceeds the durable u64 row range"
            ))
        })?;
        let expected_seq = mutation
            .base_seq()
            .checked_add(offset)
            .and_then(|seq| i64::try_from(seq).ok())
            .ok_or_else(|| {
                SessionStoreError::Internal(format!(
                    "session {id} ordinary suffix sequence overflow"
                ))
            })?;
        if stored_seq != expected_seq || stored_bytes.as_slice() != expected_bytes.as_slice() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
    }
    if rows
        .next()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .is_some()
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    drop(rows);
    drop(statement);

    let trailing_row_exists = tx
        .query_row(
            "SELECT 1 FROM session_strand_messages
             WHERE session_id = ?1 AND strand = ?2 AND seq >= ?3
             ORDER BY seq ASC
             LIMIT 1",
            params![id.to_string(), strand.as_str(), end],
            |_row| Ok(()),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .is_some();
    if require_current_tip && trailing_row_exists {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(())
}

fn component_rows_corrupted(id: &SessionId) -> SessionStoreError {
    SessionStoreError::Corrupted(id.clone())
}

fn load_verified_component_sequence_in_txn(
    tx: &Transaction<'_>,
    expected: &ComponentEventPrefixAuthority,
) -> Result<VerifiedComponentEventSequence, SessionStoreError> {
    let id = expected.session_id();
    let expected_count =
        i64::try_from(expected.event_count()).map_err(|_| component_rows_corrupted(id))?;
    let mut statement = tx
        .prepare(
            "SELECT seq, event_json, event_digest
             FROM session_component_events
             WHERE session_id = ?1 AND component = ?2 AND seq < ?3
             ORDER BY seq ASC",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let rows = statement
        .query_map(
            params![
                id.to_string(),
                expected.component().as_str(),
                expected_count
            ],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let mut stored = Vec::with_capacity(rows.len());
    for (seq, bytes, stored_digest) in rows {
        let seq = u64::try_from(seq).map_err(|_| component_rows_corrupted(id))?;
        let event = SerializedComponentEvent::from_canonical_bytes(bytes.clone())
            .map_err(|_| component_rows_corrupted(id))?;
        if event.digest().as_str() != stored_digest.as_str() {
            return Err(component_rows_corrupted(id));
        }
        stored.push(StoredComponentEventRow::new(seq, bytes));
    }
    VerifiedComponentEventSequence::verify_full(expected.clone(), stored)
        .map_err(|_| component_rows_corrupted(id))
}

fn point_check_component_predecessor_in_txn(
    tx: &Transaction<'_>,
    suffix: &PreparedComponentEventSuffix,
) -> Result<(), SessionStoreError> {
    let id = suffix.session_id();
    let component = suffix.component().as_str();
    if suffix.base_seq() > 0 {
        let predecessor_seq =
            i64::try_from(suffix.base_seq() - 1).map_err(|_| component_rows_corrupted(id))?;
        let predecessor_exists = tx
            .query_row(
                "SELECT 1 FROM session_component_events
                 WHERE session_id = ?1 AND component = ?2 AND seq = ?3",
                params![id.to_string(), component, predecessor_seq],
                |_row| Ok(()),
            )
            .optional()
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?
            .is_some();
        if !predecessor_exists {
            return Err(SessionStoreError::TranscriptContinuityViolation {
                id: id.clone(),
                previous_revision: suffix.predecessor().root_digest().to_string(),
                incoming_revision: suffix.successor().root_digest().to_string(),
                reason: format!(
                    "{} component predecessor row {} is missing",
                    suffix.component(),
                    suffix.base_seq() - 1
                ),
            });
        }
    }
    Ok(())
}

fn point_check_component_append_boundary_in_txn(
    tx: &Transaction<'_>,
    suffix: &PreparedComponentEventSuffix,
) -> Result<(), SessionStoreError> {
    point_check_component_predecessor_in_txn(tx, suffix)?;
    let id = suffix.session_id();
    let component = suffix.component().as_str();
    let successor_count = i64::try_from(suffix.successor().event_count())
        .map_err(|_| component_rows_corrupted(id))?;
    let trailing = tx
        .query_row(
            "SELECT seq FROM session_component_events
             WHERE session_id = ?1 AND component = ?2 AND seq >= ?3
             ORDER BY seq ASC LIMIT 1",
            params![id.to_string(), component, successor_count],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    if let Some(seq) = trailing {
        return Err(SessionStoreError::TranscriptContinuityViolation {
            id: id.clone(),
            previous_revision: format!("{}-component-trailing-seq:{seq}", suffix.component()),
            incoming_revision: suffix.successor().root_digest().to_string(),
            reason: "component append cannot retract rows beyond its exact successor".to_string(),
        });
    }
    Ok(())
}

fn reconcile_prepared_component_suffix_in_txn(
    tx: &Transaction<'_>,
    suffix: &PreparedComponentEventSuffix,
) -> Result<(), SessionStoreError> {
    point_check_component_append_boundary_in_txn(tx, suffix)?;
    let id = suffix.session_id();
    let component = suffix.component().as_str();
    let start = i64::try_from(suffix.base_seq()).map_err(|_| component_rows_corrupted(id))?;
    let end = i64::try_from(suffix.successor().event_count())
        .map_err(|_| component_rows_corrupted(id))?;
    let mut statement = tx
        .prepare(
            "SELECT seq, event_json, event_digest
             FROM session_component_events
             WHERE session_id = ?1 AND component = ?2 AND seq >= ?3 AND seq < ?4
             ORDER BY seq ASC",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let existing = statement
        .query_map(params![id.to_string(), component, start, end], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    drop(statement);

    let mut existing = existing.into_iter().peekable();
    let created_at_ms = now_millis();
    for (offset, event) in suffix.events().iter().enumerate() {
        let offset = u64::try_from(offset).map_err(|_| component_rows_corrupted(id))?;
        let expected_seq = suffix
            .base_seq()
            .checked_add(offset)
            .ok_or_else(|| component_rows_corrupted(id))?;
        let expected_seq_i64 =
            i64::try_from(expected_seq).map_err(|_| component_rows_corrupted(id))?;
        match existing.peek() {
            Some((stored_seq, stored_bytes, stored_digest)) if *stored_seq == expected_seq_i64 => {
                if stored_bytes.as_slice() != event.bytes()
                    || stored_digest.as_str() != event.digest().as_str()
                {
                    return Err(SessionStoreError::TranscriptContinuityViolation {
                        id: id.clone(),
                        previous_revision: format!(
                            "{}-component-seq:{expected_seq}",
                            suffix.component()
                        ),
                        incoming_revision: event.digest().to_string(),
                        reason: "component append encountered different immutable event bytes"
                            .to_string(),
                    });
                }
                existing.next();
            }
            Some((stored_seq, _, _)) if *stored_seq < expected_seq_i64 => {
                return Err(component_rows_corrupted(id));
            }
            _ => {
                tx.execute(
                    "INSERT INTO session_component_events
                         (session_id, component, seq, event_json, event_digest, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        id.to_string(),
                        component,
                        expected_seq_i64,
                        event.bytes(),
                        event.digest().as_str(),
                        created_at_ms,
                    ],
                )
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            }
        }
    }
    if existing.next().is_some() {
        return Err(component_rows_corrupted(id));
    }
    Ok(())
}

fn verify_prepared_component_suffix_rows_in_txn(
    tx: &Transaction<'_>,
    suffix: &PreparedComponentEventSuffix,
    require_current_tip: bool,
) -> Result<(), SessionStoreError> {
    if require_current_tip {
        point_check_component_append_boundary_in_txn(tx, suffix)?;
    } else {
        point_check_component_predecessor_in_txn(tx, suffix)?;
    }
    let id = suffix.session_id();
    let component = suffix.component().as_str();
    let start = i64::try_from(suffix.base_seq()).map_err(|_| component_rows_corrupted(id))?;
    let end = i64::try_from(suffix.successor().event_count())
        .map_err(|_| component_rows_corrupted(id))?;
    let mut statement = tx
        .prepare(
            "SELECT seq, event_json, event_digest
             FROM session_component_events
             WHERE session_id = ?1 AND component = ?2 AND seq >= ?3 AND seq < ?4
             ORDER BY seq ASC",
        )
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let mut rows = statement
        .query(params![id.to_string(), component, start, end])
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    for (offset, event) in suffix.events().iter().enumerate() {
        let Some(row) = rows
            .next()
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?
        else {
            return Err(component_rows_corrupted(id));
        };
        let offset = u64::try_from(offset).map_err(|_| component_rows_corrupted(id))?;
        let expected_seq = suffix
            .base_seq()
            .checked_add(offset)
            .and_then(|seq| i64::try_from(seq).ok())
            .ok_or_else(|| component_rows_corrupted(id))?;
        let stored_seq = row
            .get::<_, i64>(0)
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        let stored_bytes = row
            .get::<_, JsonColumnBytes>(1)
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?
            .into_bytes();
        let stored_digest = row
            .get::<_, String>(2)
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
        if stored_seq != expected_seq
            || stored_bytes.as_slice() != event.bytes()
            || stored_digest.as_str() != event.digest().as_str()
        {
            return Err(component_rows_corrupted(id));
        }
    }
    if rows
        .next()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .is_some()
    {
        return Err(component_rows_corrupted(id));
    }
    Ok(())
}

fn verify_prepared_component_suffix_in_txn(
    tx: &Transaction<'_>,
    suffix: &PreparedComponentEventSuffix,
) -> Result<(), SessionStoreError> {
    verify_prepared_component_suffix_rows_in_txn(tx, suffix, true)
}

fn verify_prepared_head_metadata_projection_for_owner_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    owner: HeadMetadataProjectionOwner,
    expected_predecessor_head_token: Option<&str>,
) -> Result<(), SessionStoreError> {
    let Some(identity) = head.metadata_identity() else {
        return Ok(());
    };
    let projection = head
        .metadata_projection()
        .filter(|projection| projection.identity() == identity)
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    if projection
        .mutations()
        .iter()
        .any(|mutation| !mutation.verify())
    {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }
    let head_token = session_head_cas_token(head)?;
    let reference = metadata_owner_ref_in_txn(tx, &head.id, owner)?
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    let state_id = reference.state_id.as_str();
    let state = metadata_state_in_txn(tx, &head.id, state_id)?
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    if &state.identity != identity {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }
    if projection.mutations().is_empty() {
        match projection.predecessor_identity() {
            Some(predecessor) if predecessor == identity => return Ok(()),
            None if identity.is_canonical_empty() && projection.is_full_snapshot() => {}
            _ => return Err(SessionStoreError::Corrupted(head.id.clone())),
        }
    }
    if state.transition_id != head_token || reference.head_cas_token != head_token {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }
    let lineage = tx
        .query_row(
            r"
            SELECT transition_id, predecessor_head_cas_token,
                   predecessor_state_id, successor_state_id
            FROM session_head_metadata_head_lineage
            WHERE session_id = ?1 AND successor_head_cas_token = ?2
            ",
            params![head.id.to_string(), head_token],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
    if lineage.0 != head_token
        || lineage.1.as_deref() != expected_predecessor_head_token
        || lineage.2.as_deref() != state.predecessor_state_id.as_deref()
        || lineage.3 != state_id
    {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }
    match projection.predecessor_identity() {
        Some(expected_predecessor) => {
            let predecessor_state_id = state
                .predecessor_state_id
                .as_deref()
                .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
            let predecessor_state = metadata_state_in_txn(tx, &head.id, predecessor_state_id)?
                .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
            if &predecessor_state.identity != expected_predecessor {
                return Err(SessionStoreError::Corrupted(head.id.clone()));
            }
        }
        None => {
            if state.predecessor_state_id.is_some()
                || !projection.is_full_snapshot()
                || (projection.mutations().is_empty() && !identity.is_canonical_empty())
            {
                return Err(SessionStoreError::Corrupted(head.id.clone()));
            }
        }
    }
    let stored_deltas = metadata_state_deltas_in_txn(tx, &head.id, state_id)?;
    if stored_deltas.len() != projection.mutations().len() {
        return Err(SessionStoreError::Corrupted(head.id.clone()));
    }
    for (stored, mutation) in stored_deltas.iter().zip(projection.mutations()) {
        if stored.key != mutation.key()
            || stored.key_route.as_slice() != mutation.key_route()
            || stored.predecessor_exact_value_digest.as_deref()
                != mutation
                    .predecessor()
                    .map(|identity| identity.exact_value_digest().as_str())
            || stored.successor_exact_value_digest.as_deref()
                != mutation
                    .successor()
                    .map(|cell| cell.identity().exact_value_digest().as_str())
        {
            return Err(SessionStoreError::Corrupted(head.id.clone()));
        }
        if let Some(predecessor) = mutation.predecessor() {
            let stored_predecessor = metadata_cell_in_txn(
                tx,
                &head.id,
                mutation.key(),
                predecessor.exact_value_digest().as_str(),
            )?
            .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
            if stored_predecessor.identity() != predecessor
                || stored_predecessor.key_route() != &mutation.key_route()
            {
                return Err(SessionStoreError::Corrupted(head.id.clone()));
            }
        }
        if let Some(cell) = mutation.successor() {
            let stored_cell = metadata_cell_in_txn(
                tx,
                &head.id,
                mutation.key(),
                cell.identity().exact_value_digest().as_str(),
            )?
            .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
            if stored_cell.identity() != cell.identity()
                || stored_cell.key_route() != cell.key_route()
                || stored_cell.canonical_json() != cell.canonical_json()
            {
                return Err(SessionStoreError::Corrupted(head.id.clone()));
            }
        }
        if matches!(owner, HeadMetadataProjectionOwner::PhysicalHead) {
            let current = current_metadata_cell_digest_in_txn(tx, &head.id, mutation.key())?;
            match (mutation.successor(), current) {
                (Some(cell), Some((route, digest)))
                    if route.as_slice() == mutation.key_route()
                        && digest == cell.identity().exact_value_digest().as_str() => {}
                (None, None) => {}
                _ => return Err(SessionStoreError::Corrupted(head.id.clone())),
            }
        }
    }
    Ok(())
}

/// Re-prove every SessionStore-owned row named by an exact prepared-mutation
/// retry without requiring the physical head to remain at that successor.
///
/// RuntimeStore's durable ordinary witness may stay authoritative after a
/// later physical append or rewrite. Message/component rows are immutable and
/// the successor metadata state remains reachable through the runtime-boundary
/// owner ref, so this helper validates those exact effects directly.
#[doc(hidden)]
pub fn verify_prepared_head_canonical_rows_for_exact_retry_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalMutation,
) -> Result<(), SessionStoreError> {
    verify_prepared_suffix_rows_in_txn(tx, mutation, false)?;
    if let Some(suffix) = mutation.realtime_suffix() {
        verify_prepared_component_suffix_rows_in_txn(tx, suffix, false)?;
    }

    verify_prepared_head_metadata_projection_for_owner_in_txn(
        tx,
        mutation.successor_head(),
        HeadMetadataProjectionOwner::RuntimeBoundary,
        mutation.predecessor_head_token(),
    )
}

/// Apply a prepared ordinary create/append inside the caller's transaction.
///
/// The sealed carrier binds the exact predecessor and successor. This helper
/// revalidates that predecessor against the durable head, accepts the exact
/// successor as an idempotent retry, checks only indexed live-strand boundary
/// facts, inserts the pre-serialized suffix, and writes the successor head
/// without topology settlement. It never opens or commits a transaction and
/// never scans rewrite or strand-link history.
pub fn apply_prepared_head_canonical_mutation_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalMutation,
) -> Result<HeadCanonicalMutationApplyOutcome, SessionStoreError> {
    meerkat_core::session_store::validate_model_routing_control_durable_transition(
        mutation.session_id(),
        &mutation.successor_head().model_routing_control,
        mutation
            .predecessor_head()
            .map(|head| &head.model_routing_control),
    )?;
    let current = head_row_in_txn(tx, mutation.session_id())?;
    if let Some((current_head, stored_token)) = current.as_ref() {
        let canonical_token = session_head_cas_token(current_head)?;
        if canonical_token != *stored_token {
            return Err(SessionStoreError::Corrupted(mutation.session_id().clone()));
        }
        if stored_token == mutation.successor_head_token() {
            verify_prepared_suffix_rows_in_txn(tx, mutation, true)?;
            if let Some(suffix) = mutation.realtime_suffix() {
                verify_prepared_component_suffix_in_txn(tx, suffix)?;
            }
            verify_prepared_head_metadata_projection_for_owner_in_txn(
                tx,
                mutation.successor_head(),
                HeadMetadataProjectionOwner::PhysicalHead,
                mutation.predecessor_head_token(),
            )?;
            return Ok(HeadCanonicalMutationApplyOutcome::AlreadyApplied);
        }
    }

    match (mutation.expected_cas(), current.as_ref()) {
        (SessionHeadCas::Create, None) => {
            let legacy_blob_exists = tx
                .query_row(
                    "SELECT 1 FROM sessions WHERE session_id = ?1 LIMIT 1",
                    params![mutation.session_id().to_string()],
                    |_row| Ok(()),
                )
                .optional()
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?
                .is_some();
            if legacy_blob_exists {
                // A plain save wrote this session whole: a pre-0.9 build, or
                // a non-runtime service sharing this store (one without a
                // session checkpointer saves through `SessionStore::save`).
                return Err(prepared_head_conflict(
                    mutation,
                    "<legacy whole-blob session without a canonical head: saved outside the \
                     runtime, by a pre-0.9 build or by a non-runtime service sharing this SQLite \
                     session store; a runtime-backed host cannot adopt it>",
                ));
            }
        }
        (SessionHeadCas::IfToken(expected), Some((current_head, actual)))
            if expected == actual
                && mutation
                    .predecessor_head()
                    .is_some_and(|head| head == current_head) => {}
        (_, Some((_head, token))) => {
            return Err(prepared_head_conflict(mutation, token.clone()));
        }
        (_, None) => {
            return Err(prepared_head_conflict(mutation, "absent canonical head"));
        }
    }

    point_check_materialized_append_boundary_in_txn(tx, mutation)?;
    reconcile_prepared_suffix_rows_in_txn(tx, mutation)?;
    if let Some(suffix) = mutation.realtime_suffix() {
        reconcile_prepared_component_suffix_in_txn(tx, suffix)?;
    }
    reconcile_head_metadata_transition_in_txn(
        tx,
        mutation.predecessor_head(),
        mutation.predecessor_head_token(),
        mutation.successor_head(),
        mutation.successor_head_token(),
    )?;
    let written_token = write_head_row_only_in_txn(tx, mutation.successor_head())?;
    if written_token != mutation.successor_head_token() {
        return Err(SessionStoreError::Internal(format!(
            "session {} prepared successor token changed during head write",
            mutation.session_id()
        )));
    }
    Ok(HeadCanonicalMutationApplyOutcome::Applied)
}

fn prepared_rewrite_conflict(
    mutation: &PreparedHeadCanonicalRewriteMutation,
    actual: impl Into<String>,
) -> SessionStoreError {
    SessionStoreError::TranscriptRevisionConflict {
        id: mutation.session_id().clone(),
        expected: mutation.predecessor_head_token().to_string(),
        actual: actual.into(),
    }
}

fn reconcile_prepared_rewrite_row_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalRewriteMutation,
    rewrite_idx: u64,
    step: &meerkat_core::session_store::PreparedHeadCanonicalRewriteStep,
) -> Result<(), SessionStoreError> {
    let id = mutation.session_id();
    let existing = indexed_rewrite_rows_range_in_txn(
        tx,
        id,
        rewrite_idx,
        rewrite_idx
            .checked_add(1)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?,
    )?;
    let expected = RewriteRow {
        commit: step.commit().clone(),
        parent_strand: step.parent_strand().clone(),
        parent_len: u64::try_from(step.commit().messages_before)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
        strand: step.strand().clone(),
        strand_len: u64::try_from(step.commit().messages_after)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
        graph_edge_json: Some(step.serialized_graph_edge().to_vec()),
    };
    match existing.as_slice() {
        [] => insert_rewrite_row_in_txn(tx, id, rewrite_idx, &expected),
        [(stored_idx, stored)]
            if *stored_idx == rewrite_idx
                && stored.commit == expected.commit
                && stored.parent_strand == expected.parent_strand
                && stored.parent_len == expected.parent_len
                && stored.strand == expected.strand
                && stored.strand_len == expected.strand_len
                && stored.graph_edge_json == expected.graph_edge_json =>
        {
            Ok(())
        }
        _ => Err(SessionStoreError::Corrupted(id.clone())),
    }
}

fn reconcile_prepared_rewrite_parent_transition_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalRewriteMutation,
    step: &meerkat_core::session_store::PreparedHeadCanonicalRewriteStep,
    expected_source: &TranscriptStrandId,
    expected_source_len: u64,
) -> Result<(), SessionStoreError> {
    let id = mutation.session_id();
    match step.parent_transition() {
        PreparedHeadCanonicalParentTransition::ExactAppend => {
            if step.parent_strand() != expected_source {
                return Err(SessionStoreError::InvalidTranscriptRewrite {
                    id: id.clone(),
                    reason:
                        "prepared exact-append rewrite parent is not the preceding occurrence strand"
                            .to_string(),
                });
            }
            Ok(())
        }
        PreparedHeadCanonicalParentTransition::ExactSplice(parent_splice) => {
            let expected_bridge = TranscriptStrandId::from_rewrite_parent_occurrence(step.commit());
            if parent_splice.source_strand() != expected_source
                || step.parent_strand() != &expected_bridge
                || step.parent_strand() == parent_splice.source_strand()
            {
                return Err(SessionStoreError::InvalidTranscriptRewrite {
                    id: id.clone(),
                    reason: "prepared exact-splice parent bridge has inconsistent strand identity"
                        .to_string(),
                });
            }
            let splice = parent_splice.link_splice();
            let replacement_rows = u64::try_from(parent_splice.serialized_replacement().len())
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
            if !splice.is_well_formed()
                || splice.strand_len != step.parent_base_seq()
                || replacement_rows == 0
                || splice.splice_end != splice.successor_end
                || splice.retained_rows() != replacement_rows
            {
                return Err(SessionStoreError::InvalidTranscriptRewrite {
                    id: id.clone(),
                    reason:
                        "prepared exact-splice parent bridge does not describe an exact same-cardinality replacement"
                            .to_string(),
                });
            }
            if expected_source_len != splice.successor_len() {
                return Err(SessionStoreError::TranscriptContinuityViolation {
                    id: id.clone(),
                    previous_revision: format!(
                        "strand:{} logical-rows:{expected_source_len}",
                        parent_splice.source_strand()
                    ),
                    incoming_revision: format!(
                        "rewrite-parent-source-rows:{}",
                        splice.successor_len()
                    ),
                    reason:
                        "prepared exact-splice parent bridge does not target the exact preceding strand"
                            .to_string(),
                });
            }
            if let Some(existing) = strand_link_in_txn(tx, id, step.parent_strand())? {
                if existing.successor != *parent_splice.source_strand() || existing.splice != splice
                {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
            } else {
                if strand_has_physical_rows_in_txn(tx, id, step.parent_strand())? {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
                // The bridge id is occurrence-derived and the sealed carrier
                // proves it is not the preceding source. An absent row at
                // this exact key is therefore the only admissible fresh
                // state. Cold topology verification owns detection of
                // unrelated pre-existing graph corruption.
                tx.execute(
                    "INSERT INTO session_strand_links
                         (session_id, strand, successor, strand_len, splice_start, splice_end,
                          successor_end, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        id.to_string(),
                        step.parent_strand().as_str(),
                        parent_splice.source_strand().as_str(),
                        i64::try_from(splice.strand_len)
                            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                        i64::try_from(splice.splice_start)
                            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                        i64::try_from(splice.splice_end)
                            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                        i64::try_from(splice.successor_end)
                            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                        now_millis(),
                    ],
                )
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            }
            reconcile_serialized_strand_rows_in_txn(
                tx,
                id,
                step.parent_strand(),
                splice.splice_start,
                parent_splice.serialized_replacement(),
            )
        }
    }
}

fn reconcile_prepared_rewrite_link_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalRewriteMutation,
    step: &meerkat_core::session_store::PreparedHeadCanonicalRewriteStep,
) -> Result<(), SessionStoreError> {
    let id = mutation.session_id();
    if step.strand() == step.parent_strand() {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: "prepared rewrite link points a strand at itself".to_string(),
        });
    }
    if let Some(existing) = strand_link_in_txn(tx, id, step.strand())? {
        if existing.successor == *step.parent_strand() && existing.splice == step.link_splice() {
            return Ok(());
        }
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    if strand_has_physical_rows_in_txn(tx, id, step.strand())? {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let splice = step.link_splice();
    let messages_before = u64::try_from(step.commit().messages_before)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let messages_after = u64::try_from(step.commit().messages_after)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    let replacement_rows = u64::try_from(step.serialized_replacement().len())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    if !splice.is_well_formed()
        || splice.successor_len() != messages_before
        || splice.strand_len != messages_after
        || splice.retained_rows() != replacement_rows
    {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: "prepared rewrite link does not match its sealed occurrence delta".to_string(),
        });
    }
    tx.execute(
        "INSERT INTO session_strand_links
             (session_id, strand, successor, strand_len, splice_start, splice_end,
              successor_end, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id.to_string(),
            step.strand().as_str(),
            step.parent_strand().as_str(),
            i64::try_from(splice.strand_len)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            i64::try_from(splice.splice_start)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            i64::try_from(splice.splice_end)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            i64::try_from(splice.successor_end)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            now_millis(),
        ],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    Ok(())
}

fn verify_named_strand_link_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    strand: &TranscriptStrandId,
    successor: &TranscriptStrandId,
    splice: StrandSplice,
) -> Result<(), SessionStoreError> {
    let stored = strand_link_in_txn(tx, id, strand)?
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if stored.successor != *successor || stored.splice != splice {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(())
}

/// Derive the exact successor row lineage from the predecessor head and the
/// sealed mutation deltas.
///
/// The commitment is deliberately history/occurrence aware: a rewrite back
/// to byte-identical visible content remains a distinct successor. Every
/// transition hashes only its appended/replaced rows.
fn verify_prepared_rewrite_row_lineage(
    mutation: &PreparedHeadCanonicalRewriteMutation,
) -> Result<(), SessionStoreError> {
    let id = mutation.session_id();
    let predecessor_head = mutation.predecessor_head();
    let successor_head = mutation.successor_head();
    if &predecessor_head.id != id
        || &successor_head.id != id
        || session_head_cas_token(predecessor_head)? != mutation.predecessor_head_token()
        || session_head_cas_token(successor_head)? != mutation.successor_head_token()
        || !matches!(
            mutation.expected_cas(),
            SessionHeadCas::IfToken(token) if token == mutation.predecessor_head_token()
        )
        || predecessor_head.rewrite_prefix.occurrence_count() != predecessor_head.rewrite_count
        || successor_head.rewrite_prefix.occurrence_count() != successor_head.rewrite_count
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let mut row_lineage = predecessor_head
        .message_row_prefix
        .as_ref()
        .filter(|prefix| prefix.row_count() == predecessor_head.message_count)
        .cloned()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let successor_row_lineage = successor_head
        .message_row_prefix
        .as_ref()
        .filter(|prefix| prefix.row_count() == successor_head.message_count)
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let mut rewrite_prefix = predecessor_head.rewrite_prefix.clone();
    let mut rewrite_count = predecessor_head.rewrite_count;
    let mut expected_source = predecessor_head.strand.clone();
    let mut expected_source_len = predecessor_head.message_count;
    for step in mutation.steps() {
        let messages_before = u64::try_from(step.commit().messages_before)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let messages_after = u64::try_from(step.commit().messages_after)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        if step.parent_base_seq() != expected_source_len {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let advanced = match step.parent_transition() {
            PreparedHeadCanonicalParentTransition::ExactAppend => {
                if step.parent_strand() != &expected_source {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
                row_lineage
            }
            PreparedHeadCanonicalParentTransition::ExactSplice(parent_splice) => {
                let expected_bridge =
                    TranscriptStrandId::from_rewrite_parent_occurrence(step.commit());
                let splice = parent_splice.link_splice();
                let replacement_rows = u64::try_from(parent_splice.serialized_replacement().len())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
                if parent_splice.source_strand() != &expected_source
                    || step.parent_strand() != &expected_bridge
                    || replacement_rows == 0
                    || !splice.is_well_formed()
                    || splice.strand_len != step.parent_base_seq()
                    || splice.splice_end != splice.successor_end
                    || splice.successor_len() != expected_source_len
                    || splice.retained_rows() != replacement_rows
                {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
                row_lineage
                    .replace_serialized_range(
                        splice.splice_start,
                        splice.splice_end,
                        parent_splice.serialized_replacement(),
                    )
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?
            }
        };
        let parent_row_lineage = advanced
            .extend_serialized_rows(step.serialized_parent_suffix())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        if parent_row_lineage.row_count() != messages_before {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let splice = step.link_splice();
        let replacement_rows = u64::try_from(step.serialized_replacement().len())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        if !splice.is_well_formed()
            || splice.successor_len() != messages_before
            || splice.strand_len != messages_after
            || splice.retained_rows() != replacement_rows
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let result_row_lineage = parent_row_lineage
            .replace_serialized_range(
                splice.splice_start,
                splice.successor_end,
                step.serialized_replacement(),
            )
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        if result_row_lineage.row_count() != messages_after {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        rewrite_prefix = rewrite_prefix
            .extend(step.commit())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        rewrite_count = rewrite_count
            .checked_add(1)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        expected_source = step.strand().clone();
        expected_source_len = messages_after;
        row_lineage = result_row_lineage;
    }
    if rewrite_count != successor_head.rewrite_count
        || rewrite_prefix != successor_head.rewrite_prefix
        || expected_source != successor_head.strand
        || expected_source_len != mutation.tail_base_seq()
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let final_row_lineage = row_lineage
        .extend_serialized_rows(mutation.serialized_tail())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    if &final_row_lineage != successor_row_lineage
        || final_row_lineage.row_count() != successor_head.message_count
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(())
}

/// Point-check every immutable physical fact named by one sealed rewrite.
///
/// This deliberately does not reload unchanged predecessor rows or the
/// accumulated strand graph. Exact byte-lineage is derived from the
/// predecessor head and the same prepared deltas below; cold materialization
/// re-proves only the bounded active topology and live document. Full-history
/// reproof belongs to explicit audit surfaces.
fn verify_prepared_head_canonical_rewrite_rows_named_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalRewriteMutation,
    metadata_owner: HeadMetadataProjectionOwner,
) -> Result<(), SessionStoreError> {
    let id = mutation.session_id();
    let successor_head = mutation.successor_head();
    let successor_anchor_rotated = head_has_rotated_row_lineage_anchor(successor_head)
        && successor_head.row_lineage_anchor != mutation.predecessor_head().row_lineage_anchor;
    verify_prepared_rewrite_row_lineage(mutation)?;

    let mut rewrite_idx = mutation.predecessor_head().rewrite_count;
    let mut expected_source = mutation.predecessor_head().strand.clone();
    let mut expected_source_len = mutation.predecessor_head().message_count;
    for step in mutation.steps() {
        let messages_before = u64::try_from(step.commit().messages_before)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let messages_after = u64::try_from(step.commit().messages_after)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        if step.parent_base_seq() != expected_source_len {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        match step.parent_transition() {
            PreparedHeadCanonicalParentTransition::ExactAppend => {
                if step.parent_strand() != &expected_source {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
            }
            PreparedHeadCanonicalParentTransition::ExactSplice(parent_splice) => {
                let expected_bridge =
                    TranscriptStrandId::from_rewrite_parent_occurrence(step.commit());
                let splice = parent_splice.link_splice();
                let replacement_rows = u64::try_from(parent_splice.serialized_replacement().len())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
                if parent_splice.source_strand() != &expected_source
                    || step.parent_strand() != &expected_bridge
                    || replacement_rows == 0
                    || !splice.is_well_formed()
                    || splice.strand_len != step.parent_base_seq()
                    || splice.splice_end != splice.successor_end
                    || splice.retained_rows() != replacement_rows
                    || splice.successor_len() != expected_source_len
                {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
                verify_named_strand_link_in_txn(
                    tx,
                    id,
                    step.parent_strand(),
                    parent_splice.source_strand(),
                    splice,
                )?;
                verify_serialized_strand_rows_in_txn(
                    tx,
                    id,
                    step.parent_strand(),
                    splice.splice_start,
                    parent_splice.serialized_replacement(),
                )?;
            }
        }
        let parent_len = step
            .parent_base_seq()
            .checked_add(
                u64::try_from(step.serialized_parent_suffix().len())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            )
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if parent_len != messages_before {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        verify_serialized_strand_rows_in_txn(
            tx,
            id,
            step.parent_strand(),
            step.parent_base_seq(),
            step.serialized_parent_suffix(),
        )?;
        if matches!(metadata_owner, HeadMetadataProjectionOwner::PhysicalHead)
            && let Some(parent_link) = strand_link_in_txn(tx, id, step.parent_strand())?
        {
            verify_linked_strand_physical_shape_in_txn(
                tx,
                id,
                step.parent_strand(),
                &parent_link,
                parent_len,
            )?;
        }
        let stored = indexed_rewrite_rows_range_in_txn(
            tx,
            id,
            rewrite_idx,
            rewrite_idx
                .checked_add(1)
                .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?,
        )?;
        match stored.as_slice() {
            [(stored_idx, row)]
                if *stored_idx == rewrite_idx
                    && row.commit == *step.commit()
                    && row.parent_strand == *step.parent_strand()
                    && row.parent_len == messages_before
                    && row.strand == *step.strand()
                    && row.strand_len == messages_after
                    && row.graph_edge_json.as_deref() == Some(step.serialized_graph_edge()) => {}
            _ => return Err(SessionStoreError::Corrupted(id.clone())),
        }
        let splice = step.link_splice();
        let replacement_rows = u64::try_from(step.serialized_replacement().len())
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        if !splice.is_well_formed()
            || splice.successor_len() != messages_before
            || splice.strand_len != messages_after
            || splice.retained_rows() != replacement_rows
        {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        let is_settled_successor =
            successor_anchor_rotated && step.strand() == &successor_head.strand;
        if !is_settled_successor || strand_link_in_txn(tx, id, step.strand())?.is_some() {
            verify_named_strand_link_in_txn(tx, id, step.strand(), step.parent_strand(), splice)?;
        }
        verify_serialized_strand_rows_in_txn(
            tx,
            id,
            step.strand(),
            step.link_splice().splice_start,
            step.serialized_replacement(),
        )?;
        rewrite_idx = rewrite_idx
            .checked_add(1)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        expected_source = step.strand().clone();
        expected_source_len = messages_after;
    }
    if rewrite_idx != successor_head.rewrite_count
        || expected_source != successor_head.strand
        || expected_source_len != mutation.tail_base_seq()
    {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    verify_serialized_strand_rows_in_txn(
        tx,
        id,
        &successor_head.strand,
        mutation.tail_base_seq(),
        mutation.serialized_tail(),
    )?;
    let final_message_count = mutation
        .tail_base_seq()
        .checked_add(
            u64::try_from(mutation.serialized_tail().len())
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
        )
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if final_message_count != successor_head.message_count {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let final_link = strand_link_in_txn(tx, id, &successor_head.strand)?;
    match final_link.as_ref() {
        None if successor_anchor_rotated => {
            verify_direct_rotated_anchor_rows_in_txn(tx, successor_head)?;
        }
        None => return Err(SessionStoreError::Corrupted(id.clone())),
        Some(_) => {}
    }
    if matches!(metadata_owner, HeadMetadataProjectionOwner::PhysicalHead)
        && let Some(final_link) = final_link
    {
        if final_link.splice.strand_len != mutation.tail_base_seq() {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        verify_linked_strand_physical_shape_in_txn(
            tx,
            id,
            &successor_head.strand,
            &final_link,
            successor_head.message_count,
        )?;
    }
    if let Some(suffix) = mutation.realtime_suffix() {
        verify_prepared_component_suffix_rows_in_txn(tx, suffix, false)?;
    }
    verify_prepared_head_metadata_projection_for_owner_in_txn(
        tx,
        successor_head,
        metadata_owner,
        Some(mutation.predecessor_head_token()),
    )
}

/// Re-prove every immutable SessionStore effect named by a specialized
/// rewrite after RuntimeStore has already adopted its successor.
#[doc(hidden)]
pub fn verify_prepared_head_canonical_rewrite_rows_for_exact_retry_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalRewriteMutation,
) -> Result<(), SessionStoreError> {
    verify_prepared_head_canonical_rewrite_rows_named_in_txn(
        tx,
        mutation,
        HeadMetadataProjectionOwner::RuntimeBoundary,
    )
}

/// Apply one sealed HeadCanonical rewrite using only bridge/replacement/tail
/// rows. Shared prefix/suffix rows are linked to earlier strands; no full
/// successor strand is ever staged.
pub fn apply_prepared_head_canonical_rewrite_mutation_in_txn(
    tx: &Transaction<'_>,
    mutation: &PreparedHeadCanonicalRewriteMutation,
) -> Result<HeadCanonicalMutationApplyOutcome, SessionStoreError> {
    meerkat_core::session_store::validate_model_routing_control_durable_transition(
        mutation.session_id(),
        &mutation.successor_head().model_routing_control,
        Some(&mutation.predecessor_head().model_routing_control),
    )?;
    let current = head_row_in_txn(tx, mutation.session_id())?;
    if let Some((current_head, stored_token)) = current.as_ref() {
        let canonical_token = session_head_cas_token(current_head)?;
        if canonical_token != *stored_token {
            return Err(SessionStoreError::Corrupted(mutation.session_id().clone()));
        }
        if stored_token == mutation.successor_head_token()
            && current_head == mutation.successor_head()
        {
            verify_prepared_head_canonical_rewrite_rows_named_in_txn(
                tx,
                mutation,
                HeadMetadataProjectionOwner::PhysicalHead,
            )?;
            return Ok(HeadCanonicalMutationApplyOutcome::AlreadyApplied);
        }
    }
    match current.as_ref() {
        Some((head, token))
            if token == mutation.predecessor_head_token()
                && head == mutation.predecessor_head() => {}
        Some((_head, token)) => {
            return Err(prepared_rewrite_conflict(mutation, token.clone()));
        }
        None => {
            return Err(prepared_rewrite_conflict(mutation, "absent canonical head"));
        }
    }

    verify_prepared_rewrite_row_lineage(mutation)?;

    let id = mutation.session_id();
    let mut rewrite_idx = mutation.predecessor_head().rewrite_count;
    let mut expected_source = mutation.predecessor_head().strand.clone();
    let mut expected_source_len = mutation.predecessor_head().message_count;
    for step in mutation.steps() {
        if step.parent_base_seq() != expected_source_len {
            return Err(SessionStoreError::TranscriptContinuityViolation {
                id: id.clone(),
                previous_revision: format!(
                    "strand:{expected_source} logical-rows:{expected_source_len}"
                ),
                incoming_revision: format!("rewrite-parent-base:{}", step.parent_base_seq()),
                reason: "prepared rewrite parent bridge does not begin at the sealed strand tip"
                    .to_string(),
            });
        }
        reconcile_prepared_rewrite_parent_transition_in_txn(
            tx,
            mutation,
            step,
            &expected_source,
            expected_source_len,
        )?;
        reconcile_serialized_strand_rows_in_txn(
            tx,
            id,
            step.parent_strand(),
            step.parent_base_seq(),
            step.serialized_parent_suffix(),
        )?;
        let messages_before = u64::try_from(step.commit().messages_before)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
        let bridged_len = step
            .parent_base_seq()
            .checked_add(
                u64::try_from(step.serialized_parent_suffix().len())
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
            )
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        if bridged_len != messages_before {
            return Err(SessionStoreError::Corrupted(id.clone()));
        }
        reconcile_prepared_rewrite_row_in_txn(tx, mutation, rewrite_idx, step)?;
        reconcile_prepared_rewrite_link_in_txn(tx, mutation, step)?;
        reconcile_serialized_strand_rows_in_txn(
            tx,
            id,
            step.strand(),
            step.link_splice().splice_start,
            step.serialized_replacement(),
        )?;
        rewrite_idx = rewrite_idx
            .checked_add(1)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        expected_source = step.strand().clone();
        expected_source_len = u64::try_from(step.commit().messages_after)
            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    }
    if rewrite_idx != mutation.successor_head().rewrite_count {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let final_strand = &mutation.successor_head().strand;
    if &expected_source != final_strand || expected_source_len != mutation.tail_base_seq() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    reconcile_serialized_strand_rows_in_txn(
        tx,
        id,
        final_strand,
        mutation.tail_base_seq(),
        mutation.serialized_tail(),
    )?;
    let successor_anchor_rotated = head_has_rotated_row_lineage_anchor(mutation.successor_head())
        && mutation.successor_head().row_lineage_anchor
            != mutation.predecessor_head().row_lineage_anchor;
    if successor_anchor_rotated {
        let additional_hops = mutation
            .steps()
            .len()
            .checked_mul(2)
            .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
        let hop_budget =
            ordinary_topology_hop_budget(mutation.predecessor_head(), additional_hops)?;
        let links = bounded_strand_links_for_roots_in_txn(
            tx,
            id,
            std::slice::from_ref(final_strand),
            hop_budget,
        )?;
        let settled = settle_resolved_strand_direct_in_txn(
            tx,
            id,
            final_strand,
            mutation.successor_head().message_count,
            &links,
        )?;
        verify_rotated_anchor_rows(mutation.successor_head(), &settled)?;
    }
    if let Some(suffix) = mutation.realtime_suffix() {
        reconcile_prepared_component_suffix_in_txn(tx, suffix)?;
    }
    reconcile_head_metadata_transition_in_txn(
        tx,
        Some(mutation.predecessor_head()),
        Some(mutation.predecessor_head_token()),
        mutation.successor_head(),
        mutation.successor_head_token(),
    )?;
    let written_token = write_head_row_only_in_txn(tx, mutation.successor_head())?;
    if written_token != mutation.successor_head_token() {
        return Err(SessionStoreError::Internal(format!(
            "session {} prepared rewrite successor token changed during head write",
            mutation.session_id()
        )));
    }
    retire_head_canonical_rows_in_txn(
        tx,
        mutation.successor_head(),
        mutation.transcript_retired_count(),
    )?;
    Ok(HeadCanonicalMutationApplyOutcome::Applied)
}

/// Whether schema v5's retirement table exists. Released migrations up to
/// v4 replay graphs before v5 runs; no retirement can exist before then.
fn transcript_retirements_table_exists_in_txn(
    tx: &Transaction<'_>,
) -> Result<bool, SessionStoreError> {
    tx.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'session_transcript_retirements'",
        [],
        |_| Ok(()),
    )
    .optional()
    .map(|found| found.is_some())
    .map_err(StoreError::from)
    .map_err(into_session_store_error)
}

/// The persisted retirement base of a re-anchored session graph, if any.
fn transcript_retirement_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<Option<RetiredTranscriptGraphBase>, SessionStoreError> {
    if !transcript_retirements_table_exists_in_txn(tx)? {
        return Ok(None);
    }
    let row = tx
        .query_row(
            "SELECT retired_count, base_json FROM session_transcript_retirements
             WHERE session_id = ?1",
            params![id.to_string()],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, JsonColumnBytes>(1)?)),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?;
    let Some((retired_count, base_json)) = row else {
        return Ok(None);
    };
    let base: RetiredTranscriptGraphBase = serde_json::from_slice(&base_json.into_bytes())
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    if i64::try_from(base.retired_count()).ok() != Some(retired_count) {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(Some(base))
}

/// Typed refusal for a proof that needs rewrite rows from `from_generation`
/// when the store retired rows past it.
fn refuse_rows_below_retention_cut_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    from_generation: u64,
) -> Result<(), SessionStoreError> {
    let retired = retired_rewrite_count_in_txn(tx, id)?;
    if from_generation < retired {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: format!(
                "rewrite generation {from_generation} predates the stored transcript retention cut at {retired}; its rows were retired"
            ),
        });
    }
    Ok(())
}

/// Rewrite generations retired from this session's rows (zero when none).
fn retired_rewrite_count_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<u64, SessionStoreError> {
    if !transcript_retirements_table_exists_in_txn(tx)? {
        return Ok(0);
    }
    let count = tx
        .query_row(
            "SELECT retired_count FROM session_transcript_retirements WHERE session_id = ?1",
            params![id.to_string()],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .unwrap_or(0);
    u64::try_from(count).map_err(|_| SessionStoreError::Corrupted(id.clone()))
}

/// Retire the persisted transcript graph to `target` occurrences.
///
/// Runs inside the rewrite mutation's transaction, after its head is
/// written. The stored graph is replayed and re-anchored by the graph owner
/// (`retired_through`); its base is persisted, the edge rows below the cut
/// are deleted, and strands no retained authority can reach are collected.
/// Never retires past the head's row-lineage anchor (cold row replay starts
/// there) or the newest occurrence; a target at or below the stored cut is a
/// no-op, so an exact retry is idempotent.
fn retire_head_canonical_rows_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    target: u64,
) -> Result<(), SessionStoreError> {
    let id = &head.id;
    let anchor_floor = head
        .row_lineage_anchor
        .as_ref()
        .map_or(0, SessionRowLineageAnchor::rewrite_count);
    let target = target
        .min(anchor_floor)
        .min(head.rewrite_count.saturating_sub(1));
    if target <= retired_rewrite_count_in_txn(tx, id)? {
        return Ok(());
    }
    let replayed = replay_head_canonical_history_in_txn(tx, head)?
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    let retired = replayed
        .history()
        .retired_through(
            usize::try_from(target).map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
        )
        .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason: format!("failed to retire the stored transcript graph: {error}"),
        })?;
    let base = retired
        .state()
        .retired_base()
        .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
    if retired.state().graph_prefix() != replayed.history().state().graph_prefix() {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    let base_json = serde_json::to_vec(&base).map_err(SessionStoreError::from)?;
    let durable_target =
        i64::try_from(target).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    tx.execute(
        "INSERT INTO session_transcript_retirements
             (session_id, retired_count, base_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(session_id) DO UPDATE SET
             retired_count = excluded.retired_count,
             base_json = excluded.base_json,
             created_at_ms = excluded.created_at_ms",
        params![id.to_string(), durable_target, base_json, now_millis()],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    tx.execute(
        "DELETE FROM session_rewrites WHERE session_id = ?1 AND rewrite_idx < ?2",
        params![id.to_string(), durable_target],
    )
    .map_err(StoreError::from)
    .map_err(into_session_store_error)?;
    collect_unreachable_strands_in_txn(tx, head)
}

/// Apply a deferred transcript retention cut to the rows of `head`, the
/// physical head a runtime boundary commit has just promoted, inside that
/// co-tenant runtime transaction.
///
/// An intra-run checkpoint writes its provisional successor without pruning
/// rewrite rows, so the committed boundary stays rebuildable until the run's
/// boundary commit promotes the successor; the promotion then applies the
/// live graph's cut here. The cut is clamped to `head`'s own row-lineage
/// anchor floor and below its rewrite count, and a cut at or below the stored
/// one is a no-op, so an over-large target cannot strand the promoted head
/// and a retried promotion cuts nothing twice.
#[doc(hidden)]
pub fn retire_head_canonical_rows_for_runtime_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
    target: u64,
) -> Result<(), SessionStoreError> {
    retire_head_canonical_rows_in_txn(tx, head, target)
}

/// Delete strands no retained authority can reach.
///
/// Roots are the head strand, the head's row-lineage anchor strand, and both
/// strands of every remaining rewrite row; reachability follows overlay links
/// to their successors. Everything else belonged only to retired history.
fn collect_unreachable_strands_in_txn(
    tx: &Transaction<'_>,
    head: &SessionHead,
) -> Result<(), SessionStoreError> {
    let id = &head.id;
    let sql_error = |error: rusqlite::Error| into_session_store_error(StoreError::from(error));
    let mut roots = vec![head.strand.as_str().to_string()];
    if let Some(anchor) = head.row_lineage_anchor.as_ref() {
        roots.push(anchor.strand().as_str().to_string());
    }
    {
        let mut statement = tx
            .prepare("SELECT parent_strand, strand FROM session_rewrites WHERE session_id = ?1")
            .map_err(sql_error)?;
        let rows = statement
            .query_map(params![id.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(sql_error)?;
        for row in rows {
            let (parent, strand) = row.map_err(sql_error)?;
            roots.push(parent);
            roots.push(strand);
        }
    }
    let successors = {
        let mut statement = tx
            .prepare("SELECT strand, successor FROM session_strand_links WHERE session_id = ?1")
            .map_err(sql_error)?;
        let rows = statement
            .query_map(params![id.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(sql_error)?;
        rows.collect::<Result<BTreeMap<_, _>, _>>()
            .map_err(sql_error)?
    };
    let mut reachable = BTreeSet::new();
    let mut pending = roots;
    while let Some(strand) = pending.pop() {
        if let Some(successor) = successors.get(&strand) {
            pending.push(successor.clone());
        }
        reachable.insert(strand);
    }
    let stored = {
        let mut statement = tx
            .prepare(
                "SELECT strand FROM session_strand_messages WHERE session_id = ?1
                 UNION SELECT strand FROM session_strand_links WHERE session_id = ?1",
            )
            .map_err(sql_error)?;
        let rows = statement
            .query_map(params![id.to_string()], |row| row.get::<_, String>(0))
            .map_err(sql_error)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql_error)?
    };
    for strand in stored.iter().filter(|strand| !reachable.contains(*strand)) {
        for sql in [
            "DELETE FROM session_strand_messages WHERE session_id = ?1 AND strand = ?2",
            "DELETE FROM session_strand_links WHERE session_id = ?1 AND strand = ?2",
        ] {
            tx.execute(sql, params![id.to_string(), strand])
                .map_err(sql_error)?;
        }
    }
    Ok(())
}

fn materialize_slim_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
    head: &SessionHead,
    stored_token: &str,
) -> Result<Session, SessionStoreError> {
    if &head.id != id || session_head_cas_token(head)? != stored_token {
        return Err(SessionStoreError::Corrupted(id.clone()));
    }
    Ok(verify_physical_head_canonical_in_txn(tx, head)?
        .session()
        .as_ref()
        .clone())
}

/// Head-canonical compat write: delta-append when the incoming transcript
/// extends the persisted head strand, otherwise a `rebase:` strand switch.
///
/// The rebase branch writes a whole transcript of rows, but the head write
/// point-settles (or, for rewrite-free state, deletes) only the exact strand
/// it left. It never scans the accumulated rewrite/link graph.
fn write_head_canonical_session_in_txn(
    tx: &Transaction<'_>,
    session: &Session,
    head: &SessionHead,
) -> Result<(), SessionStoreError> {
    let id = session.id();
    meerkat_core::session_store::validate_model_routing_control_durable_transition(
        id,
        session.model_routing_control(),
        Some(&head.model_routing_control),
    )?;
    let live = session.messages();
    let prev_count = usize::try_from(head.message_count)
        .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
    // A superseded head strand no longer owns its rows, so it cannot be
    // appended to; such a head rebases onto a fresh materialized strand.
    let head_is_materialized = strand_link_in_txn(tx, id, &head.strand)?.is_none();
    let plain_append = head_is_materialized
        && live.len() >= prev_count
        && session
            .transcript_prefix_digest(prev_count)
            .map_err(SessionStoreError::from)?
            == head.head_revision;
    let strand = if plain_append {
        if live.len() > prev_count {
            insert_strand_rows_in_txn(
                tx,
                id,
                &head.strand,
                head.message_count,
                &live[prev_count..],
            )?;
        }
        head.strand.clone()
    } else {
        let live_digest = transcript_messages_digest(live).map_err(SessionStoreError::from)?;
        let rebased = TranscriptStrandId::rebase(&live_digest);
        insert_strand_rows_in_txn(tx, id, &rebased, 0, live)?;
        rebased
    };
    let new_head = SessionHead::from_session(session, strand, head.rewrite_count)?;
    write_head_row_in_txn(tx, &new_head)?;
    Ok(())
}

/// SQLite-backed session store with one connection per operation.
pub struct SqliteSessionStore {
    path: PathBuf,
    options: SqliteConnectionOptions,
}

impl SqliteSessionStore {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        Self::open_with_options(path, SqliteConnectionOptions::default())
    }

    pub fn open_with_options(
        path: impl Into<PathBuf>,
        options: SqliteConnectionOptions,
    ) -> Result<Self, StoreError> {
        let path = path.into();
        let _guard = meerkat_sqlite::OperationGuard::for_database(&path)?;
        let conn = open_session_connection(&path, options)?;
        drop(conn);
        Ok(Self { path, options })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Test-only interleaving point between a read path's head-row read and the
/// metadata projection it attaches: a test arms it for one database path to
/// land a concurrent commit exactly there.
#[cfg(test)]
pub(crate) mod head_read_interleaving {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    type Hook = Box<dyn FnOnce() + Send>;

    static ARMED: Mutex<Vec<(PathBuf, Hook)>> = Mutex::new(Vec::new());

    pub(crate) fn arm(path: &Path, hook: impl FnOnce() + Send + 'static) {
        ARMED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((path.to_path_buf(), Box::new(hook)));
    }

    pub(crate) fn fire(path: &Path) {
        let hook = {
            let mut armed = ARMED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            armed
                .iter()
                .position(|(armed_path, _)| armed_path == path)
                .map(|index| armed.remove(index).1)
        };
        if let Some(hook) = hook {
            hook();
        }
    }
}

impl SqliteSessionStore {
    /// Run `op` in one immediate write transaction on a blocking thread. The
    /// thread holds the calling task's scoped session hosting claims until it
    /// returns (#1813), so a store-only write's claim outlives a cancelled
    /// caller.
    async fn in_write_txn<T, F>(&self, op: F) -> Result<T, SessionStoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T, SessionStoreError> + Send + 'static,
    {
        let path = self.path.clone();
        let options = self.options;
        meerkat_core::session_hosting::spawn_blocking_holding_claim(
            move || -> Result<T, SessionStoreError> {
                let _guard = meerkat_sqlite::OperationGuard::for_database(&path)
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                let mut conn =
                    open_session_connection(&path, options).map_err(into_session_store_error)?;
                let tx = begin_immediate_transaction_with_options(&mut conn, options)
                    .map_err(into_session_store_error)?;
                let value = op(&tx)?;
                tx.commit()
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                Ok(value)
            },
        )
        .await
        .map_err(StoreError::Join)
        .map_err(into_session_store_error)?
    }

    /// Consistent multi-row read snapshot without taking the write lock.
    async fn in_read_txn<T, F>(&self, op: F) -> Result<T, SessionStoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T, SessionStoreError> + Send + 'static,
    {
        let path = self.path.clone();
        let options = self.options;
        meerkat_core::session_hosting::spawn_blocking_holding_claim(
            move || -> Result<T, SessionStoreError> {
                let _guard = meerkat_sqlite::OperationGuard::for_database(&path)
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                let mut conn =
                    open_session_connection(&path, options).map_err(into_session_store_error)?;
                let tx = conn
                    .transaction()
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                let value = op(&tx)?;
                tx.commit()
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                Ok(value)
            },
        )
        .await
        .map_err(StoreError::Join)
        .map_err(into_session_store_error)?
    }
}

#[async_trait]
impl SessionStore for SqliteSessionStore {
    async fn save(&self, session: &Session) -> Result<(), SessionStoreError> {
        // F1 closure (wave-c C-H1): reject shrink-attempts at the trait
        // boundary before the row is overwritten on disk.
        let session = session.clone();
        self.in_write_txn(move |tx| {
            if let Some((head, stored_token)) = head_row_in_txn(tx, session.id())? {
                // Head-canonical: retained history lives out-of-line; the
                // plain save writes ONLY the delta rows + the small head.
                let previous = materialize_slim_in_txn(tx, session.id(), &head, &stored_token)?;
                head_canonical_plain_save_guard_with_prefix_witness(
                    &session,
                    &previous,
                    head.rewrite_count,
                    &head.rewrite_prefix,
                    SaveGuardWitness::none().with_previous_revision(&head.head_revision),
                )?;
                // Rewriting the head as a flat strand would orphan the last
                // rewrite edge. Keep the strand and append only direct rows.
                if head.rewrite_count > 0 {
                    let mutation = PreparedHeadCanonicalMutation::prepare_plain_save_after_rewrite(
                        session, previous, head,
                    )?;
                    let _ = apply_prepared_head_canonical_mutation_in_txn(tx, &mutation)?;
                    return Ok(());
                }
                write_head_canonical_session_in_txn(tx, &session, &head)?;
                return Ok(());
            }
            let previous =
                load_session_snapshot_in_txn(tx, session.id()).map_err(into_session_store_error)?;
            meerkat_core::session_store::append_only_save_guard(&session, previous.as_ref())?;
            write_session_snapshot_in_txn(tx, &session).map_err(into_session_store_error)?;
            Ok(())
        })
        .await
    }

    async fn save_transcript_rewrite(
        &self,
        session: &Session,
        commit: &meerkat_core::TranscriptRewriteCommit,
    ) -> Result<(), SessionStoreError> {
        let session = session.clone();
        let commit = commit.clone();
        self.in_write_txn(move |tx| {
            if head_row_in_txn(tx, session.id())?.is_some() {
                // A TranscriptRewriteRecord does not bind the occurrence
                // generation, parent advance, graph prefix, or row-lineage
                // witnesses needed by cold replay. Never manufacture or
                // adopt a NULL edge for a current HeadCanonical session.
                return Err(legacy_head_canonical_rewrite_error(session.id()));
            }
            let previous =
                load_session_snapshot_in_txn(tx, session.id()).map_err(into_session_store_error)?;
            meerkat_core::session_store::transcript_rewrite_save_guard(
                &session,
                previous.as_ref(),
                &commit,
            )?;
            write_session_snapshot_in_txn(tx, &session).map_err(into_session_store_error)?;
            Ok(())
        })
        .await
    }

    async fn save_authoritative_projection(
        &self,
        session: &Session,
    ) -> Result<(), SessionStoreError> {
        let session = session.clone();
        self.in_write_txn(move |tx| {
            if let Some((head, stored_token)) = head_row_in_txn(tx, session.id())? {
                if session_head_cas_token(&head)? != stored_token {
                    return Err(SessionStoreError::Corrupted(session.id().clone()));
                }
                write_head_canonical_session_in_txn(tx, &session, &head)?;
                return Ok(());
            }
            let previous =
                load_session_snapshot_in_txn(tx, session.id()).map_err(into_session_store_error)?;
            meerkat_core::session_store::validate_model_routing_control_durable_transition(
                session.id(),
                session.model_routing_control(),
                previous.as_ref().map(Session::model_routing_control),
            )?;
            write_session_snapshot_in_txn(tx, &session).map_err(into_session_store_error)?;
            Ok(())
        })
        .await
    }

    async fn save_authoritative_projection_if_current_revision(
        &self,
        session: &Session,
        expected_current_revision: Option<String>,
    ) -> Result<(), SessionStoreError> {
        let session = session.clone();
        self.in_write_txn(move |tx| {
            if let Some((head, stored_token)) = head_row_in_txn(tx, session.id())? {
                // The caller's token was computed over the slim
                // materialization it loaded; the same deterministic
                // materialization is compared here.
                let previous = materialize_slim_in_txn(tx, session.id(), &head, &stored_token)?;
                meerkat_core::session_store::authoritative_projection_current_revision_guard(
                    &session,
                    Some(&previous),
                    expected_current_revision.as_deref(),
                )?;
                write_head_canonical_session_in_txn(tx, &session, &head)?;
                return Ok(());
            }
            let previous =
                load_session_snapshot_in_txn(tx, session.id()).map_err(into_session_store_error)?;
            meerkat_core::session_store::authoritative_projection_current_revision_guard(
                &session,
                previous.as_ref(),
                expected_current_revision.as_deref(),
            )?;
            write_session_snapshot_in_txn(tx, &session).map_err(into_session_store_error)?;
            Ok(())
        })
        .await
    }

    async fn load(&self, id: &SessionId) -> Result<Option<Session>, SessionStoreError> {
        let id = id.clone();
        #[cfg(test)]
        let interleaving_path = self.path.clone();
        // One read transaction: the head row and the rows and metadata it
        // names come from one snapshot, so a commit that lands between them is
        // never read half before and half after (`SessionStoreError::Corrupted`
        // is never a writer race).
        self.in_read_txn(move |tx| {
            if let Some((head, stored_token)) = head_row_in_txn(tx, &id)? {
                #[cfg(test)]
                head_read_interleaving::fire(&interleaving_path);
                // Slim, no history metadata — the O(live) cold-resume contract.
                return Ok(Some(materialize_slim_in_txn(
                    tx,
                    &id,
                    &head,
                    &stored_token,
                )?));
            }
            load_session_snapshot_in_txn(tx, &id).map_err(into_session_store_error)
        })
        .await
    }

    async fn list(&self, filter: SessionFilter) -> Result<Vec<SessionMeta>, SessionStoreError> {
        #[cfg(test)]
        let interleaving_path = self.path.clone();
        // One read transaction: the head rows and the metadata projection
        // each of them names come from one snapshot, so a commit that lands
        // between them is never read half before and half after.
        self.in_read_txn(move |tx| {
            enum ListedSession {
                Head {
                    raw_id: String,
                    head_json: Vec<u8>,
                    stored_token: String,
                },
                Legacy(SessionMeta),
            }

            let created_after = filter.created_after.map(system_time_millis);
            let updated_after = filter.updated_after.map(system_time_millis);
            let offset = i64::try_from(filter.offset.unwrap_or(0)).map_err(|_| {
                SessionStoreError::Internal("session list offset exceeds SQLite range".to_string())
            })?;
            // SQLite's documented LIMIT -1 form means "no limit" while still
            // admitting an OFFSET. This keeps pagination in the query for both
            // bounded and unbounded callers.
            let limit = match filter.limit {
                Some(limit) => i64::try_from(limit).map_err(|_| {
                    SessionStoreError::Internal(
                        "session list limit exceeds SQLite range".to_string(),
                    )
                })?,
                None => -1,
            };

            // Page the compact head/legacy projections first. In particular,
            // do not resolve every digest-addressed metadata payload only to
            // discard most of them during in-memory pagination.
            // Order the UNION ALL directly so SQLite can merge the two
            // updated indexes and stop once it has filled the page.
            let mut statement = tx
                .prepare(
                    r"
                    SELECT session_id, created_at_ms, updated_at_ms, message_count,
                           total_tokens, head_json AS projection_json,
                           cas_token, 1 AS is_head
                    FROM session_heads
                    WHERE (?1 IS NULL OR created_at_ms >= ?1)
                      AND (?2 IS NULL OR updated_at_ms >= ?2)

                    UNION ALL

                    SELECT session_id, created_at_ms, updated_at_ms, message_count,
                           total_tokens, metadata_json AS projection_json,
                           NULL AS cas_token, 0 AS is_head
                    FROM sessions AS legacy
                    WHERE (?1 IS NULL OR created_at_ms >= ?1)
                      AND (?2 IS NULL OR updated_at_ms >= ?2)
                      AND NOT EXISTS (
                          SELECT 1
                          FROM session_heads AS canonical
                          WHERE canonical.session_id = legacy.session_id
                      )
                    ORDER BY updated_at_ms DESC, session_id ASC
                    LIMIT ?3 OFFSET ?4
                    ",
                )
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            let selected = statement
                .query_map(
                    params![created_after, updated_after, limit, offset],
                    |row| {
                        if row.get::<_, i64>(7)? == 1 {
                            Ok(ListedSession::Head {
                                raw_id: row.get(0)?,
                                head_json: row.get::<_, JsonColumnBytes>(5)?.into_bytes(),
                                stored_token: row.get(6)?,
                            })
                        } else {
                            Ok(ListedSession::Legacy(session_meta_from_row(row)?))
                        }
                    },
                )
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            drop(statement);
            #[cfg(test)]
            head_read_interleaving::fire(&interleaving_path);

            let mut metas = Vec::with_capacity(selected.len());
            for selected in selected {
                match selected {
                    ListedSession::Head {
                        raw_id,
                        head_json,
                        stored_token,
                    } => {
                        let id = parse_session_id(raw_id).map_err(into_session_store_error)?;
                        let mut head: SessionHead = serde_json::from_slice(&head_json)
                            .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
                        if head.id != id || session_head_cas_token(&head)? != stored_token {
                            return Err(SessionStoreError::Corrupted(id));
                        }
                        attach_head_metadata_projection(
                            tx,
                            &mut head,
                            HeadMetadataProjectionOwner::PhysicalHead,
                        )?;
                        metas.push(session_meta_from_head(&head)?);
                    }
                    ListedSession::Legacy(meta) => metas.push(meta),
                }
            }
            Ok(metas)
        })
        .await
    }

    /// Metadata-only partial read over the durable head projection and its
    /// authenticated metadata cells — head row wins, the legacy session row
    /// is the fallback. Never touches `session_json` or strand rows.
    async fn load_meta(&self, id: &SessionId) -> Result<Option<SessionMeta>, SessionStoreError> {
        let id = id.clone();
        #[cfg(test)]
        let interleaving_path = self.path.clone();
        // One read transaction, as in `list`: the head row and the metadata
        // projection it names come from one snapshot.
        self.in_read_txn(move |tx| {
            let head_row = tx
                .query_row(
                    r"
                    SELECT head_json, cas_token
                    FROM session_heads
                    WHERE session_id = ?1
                    ",
                    params![id.to_string()],
                    |row| {
                        Ok((
                            row.get::<_, JsonColumnBytes>(0)?.into_bytes(),
                            row.get::<_, String>(1)?,
                        ))
                    },
                )
                .optional()
                .map_err(StoreError::from)
                .map_err(into_session_store_error)?;
            #[cfg(test)]
            head_read_interleaving::fire(&interleaving_path);
            if let Some((head_json, stored_token)) = head_row {
                let mut head: SessionHead = serde_json::from_slice(&head_json)
                    .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
                if head.id != id || session_head_cas_token(&head)? != stored_token {
                    return Err(SessionStoreError::Corrupted(id));
                }
                attach_head_metadata_projection(
                    tx,
                    &mut head,
                    HeadMetadataProjectionOwner::PhysicalHead,
                )?;
                return Ok(Some(session_meta_from_head(&head)?));
            }
            tx.query_row(
                r"
                SELECT session_id, created_at_ms, updated_at_ms, message_count,
                       total_tokens, metadata_json
                FROM sessions
                WHERE session_id = ?1
                ",
                params![id.to_string()],
                session_meta_from_row,
            )
            .optional()
            .map_err(StoreError::from)
            .map_err(into_session_store_error)
        })
        .await
    }

    async fn delete(&self, id: &SessionId) -> Result<(), SessionStoreError> {
        let id = id.clone();
        self.in_write_txn(move |tx| {
            delete_all_session_rows_in_txn(tx, &id)?;
            Ok(())
        })
        .await
    }

    async fn delete_if_current_revision(
        &self,
        id: &SessionId,
        expected_current_revision: &str,
    ) -> Result<bool, SessionStoreError> {
        let session_id = id.clone();
        let expected_current_revision = expected_current_revision.to_string();
        self.in_write_txn(move |tx| {
            let previous = if let Some((head, stored_token)) = head_row_in_txn(tx, &session_id)? {
                Some(materialize_slim_in_txn(
                    tx,
                    &session_id,
                    &head,
                    &stored_token,
                )?)
            } else {
                load_session_snapshot_in_txn(tx, &session_id).map_err(into_session_store_error)?
            };
            let Some(previous) = previous else {
                return Ok(false);
            };
            let previous_token =
                meerkat_core::session_store::session_projection_cas_token(&previous)?;
            if previous_token != expected_current_revision {
                return Ok(false);
            }
            delete_all_session_rows_in_txn(tx, &session_id)?;
            Ok(true)
        })
        .await
    }

    fn as_incremental(self: Arc<Self>) -> Option<Arc<dyn IncrementalSessionStore>> {
        Some(self)
    }
}

fn session_meta_from_head(head: &SessionHead) -> Result<SessionMeta, SessionStoreError> {
    let message_count = usize::try_from(head.message_count)
        .map_err(|_| SessionStoreError::Corrupted(head.id.clone()))?;
    Ok(SessionMeta {
        id: head.id.clone(),
        created_at: head.created_at,
        updated_at: head.updated_at,
        message_count,
        total_tokens: head.usage.total_tokens(),
        metadata: head.materialized_metadata()?,
    })
}

fn session_meta_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionMeta> {
    let metadata_json = row.get::<_, JsonColumnBytes>(5)?.into_bytes();
    let metadata = serde_json::from_slice(&metadata_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let id = parse_session_id(row.get(0)?).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })?;
    // Derived projection counters are stored as i64; negative or
    // out-of-range values are impossible durable states and fail closed
    // (terminal-truth store-metadata cluster).
    let message_count = usize::try_from(row.get::<_, i64>(3)?).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            3,
            rusqlite::types::Type::Integer,
            Box::new(StoreError::Corrupted(id.clone())),
        )
    })?;
    let total_tokens = u64::try_from(row.get::<_, i64>(4)?).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            4,
            rusqlite::types::Type::Integer,
            Box::new(StoreError::Corrupted(id.clone())),
        )
    })?;
    Ok(SessionMeta {
        id,
        created_at: millis_to_system_time(row.get(1)?),
        updated_at: millis_to_system_time(row.get(2)?),
        message_count,
        total_tokens,
        metadata,
    })
}

fn delete_all_session_rows_in_txn(
    tx: &Transaction<'_>,
    id: &SessionId,
) -> Result<(), SessionStoreError> {
    let retained_runtime_boundary = tx
        .query_row(
            r"
            SELECT 1
            FROM session_head_metadata_refs
            WHERE session_id = ?1 AND owner = 'runtime_boundary'
            LIMIT 1
            ",
            params![id.to_string()],
            |_row| Ok(()),
        )
        .optional()
        .map_err(StoreError::from)
        .map_err(into_session_store_error)?
        .is_some();
    if retained_runtime_boundary {
        return Err(SessionStoreError::InvalidTranscriptRewrite {
            id: id.clone(),
            reason:
                "session deletion requires its retained runtime-boundary authority to be deleted first"
                    .to_string(),
        });
    }
    for sql in [
        "DELETE FROM sessions WHERE session_id = ?1",
        "DELETE FROM session_strand_messages WHERE session_id = ?1",
        "DELETE FROM session_strand_links WHERE session_id = ?1",
        "DELETE FROM session_rewrites WHERE session_id = ?1",
        "DELETE FROM session_transcript_retirements WHERE session_id = ?1",
        "DELETE FROM session_component_events WHERE session_id = ?1",
        "DELETE FROM session_head_metadata_refs WHERE session_id = ?1",
        "DELETE FROM session_head_metadata_head_lineage WHERE session_id = ?1",
        "DELETE FROM session_head_metadata_state_deltas WHERE session_id = ?1",
        "DELETE FROM session_head_metadata_states WHERE session_id = ?1",
        "DELETE FROM session_head_metadata_current WHERE session_id = ?1",
        "DELETE FROM session_head_metadata_cells WHERE session_id = ?1",
        "DELETE FROM session_heads WHERE session_id = ?1",
    ] {
        tx.execute(sql, params![id.to_string()])
            .map_err(StoreError::from)
            .map_err(into_session_store_error)?;
    }
    Ok(())
}

fn legacy_head_canonical_rewrite_error(id: &SessionId) -> SessionStoreError {
    SessionStoreError::InvalidTranscriptRewrite {
        id: id.clone(),
        reason: "HeadCanonical rewrites require PreparedHeadCanonicalRewriteMutation; the legacy TranscriptRewriteRecord path cannot prove an exact compact replay edge"
            .to_string(),
    }
}

#[async_trait]
impl IncrementalSessionStore for SqliteSessionStore {
    fn transcript_row_retention(&self) -> meerkat_core::TranscriptRowRetention {
        meerkat_core::TranscriptRowRetention::RetiresToCut
    }

    async fn activate_head_canonical_store(
        &self,
    ) -> Result<HeadCanonicalStoreActivation, SessionStoreError> {
        self.in_write_txn(|tx| activate_head_canonical_store_in_txn(tx, None))
            .await
    }

    async fn stage_legacy_inline_images(
        &self,
        blob_store: &dyn meerkat_core::BlobStore,
    ) -> Result<BTreeSet<meerkat_core::BlobId>, SessionStoreError> {
        // Read every legacy session, and release the database, before the
        // first blob store write.
        let legacy = self
            .in_read_txn(unmigrated_legacy_blob_sessions_in_txn)
            .await?;
        let mut stored = BTreeSet::new();
        for session in &legacy {
            let externalized = session.with_inline_images_externalized().map_err(|error| {
                SessionStoreError::InvalidTranscriptRewrite {
                    id: session.id().clone(),
                    reason: format!(
                        "failed to move the legacy blob session's inline images out: {error}"
                    ),
                }
            })?;
            let Some(externalized) = externalized else {
                continue;
            };
            for payload in externalized.payloads {
                if stored.contains(&payload.blob_id) {
                    continue;
                }
                let blob = blob_store
                    .put_image(&payload.media_type, &payload.data)
                    .await
                    .map_err(|error| {
                        SessionStoreError::Internal(format!(
                            "storing inline image {} of session {} failed: {error}",
                            payload.blob_id.as_str(),
                            session.id()
                        ))
                    })?;
                if blob.blob_id != payload.blob_id {
                    return Err(SessionStoreError::Internal(format!(
                        "the blob store addressed inline image {} of session {} as {}; staging needs the image's content address",
                        payload.blob_id.as_str(),
                        session.id(),
                        blob.blob_id.as_str()
                    )));
                }
                stored.insert(payload.blob_id);
            }
        }
        Ok(stored)
    }

    async fn activate_head_canonical_store_with_staged_images(
        &self,
        staged: &BTreeSet<meerkat_core::BlobId>,
    ) -> Result<HeadCanonicalStoreActivation, SessionStoreError> {
        let staged = staged.clone();
        self.in_write_txn(move |tx| activate_head_canonical_store_in_txn(tx, Some(&staged)))
            .await
    }

    async fn cross_head_canonical_authority(
        &self,
        id: &SessionId,
    ) -> Result<HeadCanonicalAuthorityCrossing, SessionStoreError> {
        let id = id.clone();
        self.in_write_txn(move |tx| cross_head_canonical_authority_in_txn(tx, &id, None))
            .await
    }

    async fn append_messages(
        &self,
        id: &SessionId,
        strand: &TranscriptStrandId,
        base_seq: u64,
        messages: &[Message],
    ) -> Result<(), SessionStoreError> {
        let id = id.clone();
        let strand = strand.clone();
        let messages = messages.to_vec();
        self.in_write_txn(move |tx| {
            // First incremental write on a blob-only session migrates it.
            let _ = ensure_head_canonical_for_write_in_txn(tx, &id)?;
            insert_strand_rows_in_txn(tx, &id, &strand, base_seq, &messages)
        })
        .await
    }

    async fn commit_rewrite(
        &self,
        id: &SessionId,
        _record: &TranscriptRewriteRecord,
        _expected: SessionHeadCas,
    ) -> Result<SessionHead, SessionStoreError> {
        Err(legacy_head_canonical_rewrite_error(id))
    }

    async fn save_head(
        &self,
        head: &SessionHead,
        expected: SessionHeadCas,
    ) -> Result<(), SessionStoreError> {
        let head = head.clone();
        self.in_write_txn(move |tx| {
            let stored = ensure_head_canonical_for_write_in_txn(tx, &head.id)?;
            let replay_start = head
                .row_lineage_anchor
                .as_ref()
                .map_or(0, |anchor| anchor.rewrite_count());
            if post_anchor_rewrite_graph_edge_is_missing_in_txn(
                tx,
                &head.id,
                replay_start,
                head.rewrite_count,
            )? {
                return Err(legacy_head_canonical_rewrite_error(&head.id));
            }
            let hop_budget = ordinary_topology_hop_budget(&head, 0)?;
            let links = bounded_strand_links_for_roots_in_txn(
                tx,
                &head.id,
                std::slice::from_ref(&head.strand),
                hop_budget,
            )?;
            let strand_len = strand_logical_len_in_txn(tx, &head.id, &head.strand, &links)?;
            // Retired generations no longer have rows but still count.
            let recorded = rewrite_row_count_in_txn(tx, &head.id)?
                .checked_add(retired_rewrite_count_in_txn(tx, &head.id)?)
                .ok_or_else(|| SessionStoreError::Corrupted(head.id.clone()))?;
            validate_save_head_transition(
                &head,
                stored.as_ref().map(|(h, t)| (h, t.as_str())),
                &expected,
                strand_len,
                recorded,
            )?;
            write_head_row_in_txn(tx, &head)?;
            Ok(())
        })
        .await
    }

    async fn load_head(&self, id: &SessionId) -> Result<Option<SessionHead>, SessionStoreError> {
        let id = id.clone();
        #[cfg(test)]
        let interleaving_path = self.path.clone();
        self.in_read_txn(move |tx| {
            if let Some((head, token)) = head_row_in_txn(tx, &id)? {
                #[cfg(test)]
                head_read_interleaving::fire(&interleaving_path);
                if session_head_cas_token(&head)? != token {
                    return Err(SessionStoreError::Corrupted(id));
                }
                return Ok(Some(head));
            }
            // Blob-only session: synthesize read-only (no write). The layout
            // is deterministic, so the token a caller derives here matches
            // the one the first migrating write persists.
            let Some(session) =
                load_session_snapshot_in_txn(tx, &id).map_err(into_session_store_error)?
            else {
                return Ok(None);
            };
            let (_retained, head) = retained_layout_for_blob_session(&session)?;
            Ok(Some(head))
        })
        .await
    }

    async fn apply_prepared_head_canonical_mutation(
        &self,
        mutation: &PreparedHeadCanonicalMutation,
    ) -> Result<String, SessionStoreError> {
        let mutation = mutation.clone();
        self.in_write_txn(move |tx| {
            let _ = apply_prepared_head_canonical_mutation_in_txn(tx, &mutation)?;
            Ok(mutation.successor_head_token().to_string())
        })
        .await
    }

    async fn apply_prepared_head_canonical_rewrite_mutation(
        &self,
        mutation: &PreparedHeadCanonicalRewriteMutation,
    ) -> Result<String, SessionStoreError> {
        let mutation = mutation.clone();
        self.in_write_txn(move |tx| {
            let _ = apply_prepared_head_canonical_rewrite_mutation_in_txn(tx, &mutation)?;
            Ok(mutation.successor_head_token().to_string())
        })
        .await
    }

    async fn verify_current_head(&self, expected: &SessionHead) -> Result<(), SessionStoreError> {
        let expected = expected.clone();
        self.in_read_txn(move |tx| {
            current_head_row_matching_in_txn(tx, &expected)?;
            Ok(())
        })
        .await
    }

    async fn materialize_head(
        &self,
        expected: &SessionHead,
    ) -> Result<meerkat_core::VerifiedSessionHeadMaterialization, SessionStoreError> {
        let expected = expected.clone();
        self.in_read_txn(move |tx| {
            let current = current_head_row_matching_in_txn(tx, &expected)?;
            verify_physical_head_canonical_in_txn(tx, &current)
        })
        .await
    }

    async fn load_messages(
        &self,
        id: &SessionId,
        strand: &TranscriptStrandId,
        range: std::ops::Range<u64>,
    ) -> Result<Vec<Message>, SessionStoreError> {
        let id = id.clone();
        let strand = strand.clone();
        self.in_read_txn(move |tx| {
            if let Some(current) = head_row_in_txn(tx, &id)? {
                return Ok(strand_messages_with_bounded_topology_in_txn(
                    tx, &id, &strand, range, current,
                )?
                .0);
            }
            let Some(session) =
                load_session_snapshot_in_txn(tx, &id).map_err(into_session_store_error)?
            else {
                return Err(SessionStoreError::NotFound(id));
            };
            let (retained, _head) = retained_layout_for_blob_session(&session)?;
            let rows = blob_strand_messages(&session, &retained.layout, &strand)?;
            let start = usize::try_from(range.start)
                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
            let end =
                usize::try_from(range.end).map_err(|_| SessionStoreError::Corrupted(id.clone()))?;
            if start > end || end > rows.len() {
                return Err(SessionStoreError::Corrupted(id));
            }
            Ok(rows[start..end].to_vec())
        })
        .await
    }

    async fn load_rewrites(
        &self,
        id: &SessionId,
    ) -> Result<Vec<TranscriptRewriteRecord>, SessionStoreError> {
        let id = id.clone();
        self.in_read_txn(move |tx| {
            if let Some((head, _token)) = head_row_in_txn(tx, &id)? {
                let rows = rewrite_rows_in_txn(tx, &id, head.rewrite_count)?;
                // One link map for the whole reconstruction: each retained
                // body resolves through its exact overlay chain.
                let links = strand_links_in_txn(tx, &id)?;
                return rows
                    .into_iter()
                    .map(|row| {
                        let parent_messages = strand_messages_with_links_in_txn(
                            tx,
                            &id,
                            &row.parent_strand,
                            0..row.parent_len,
                            &links,
                        )?;
                        let revision_messages = strand_messages_with_links_in_txn(
                            tx,
                            &id,
                            &row.strand,
                            0..row.strand_len,
                            &links,
                        )?;
                        reconstruct_rewrite_record(
                            &id,
                            row.commit,
                            parent_messages,
                            revision_messages,
                        )
                    })
                    .collect();
            }
            let Some(session) =
                load_session_snapshot_in_txn(tx, &id).map_err(into_session_store_error)?
            else {
                return Ok(Vec::new());
            };
            let history = session
                .validated_transcript_history_state()
                .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
                    id: id.clone(),
                    reason: format!("stored transcript history state is malformed: {error}"),
                })?;
            let (retained, _head) = retained_layout_for_blob_session(&session)?;
            let layout = retained.layout;
            let Some(history) = history else {
                if layout.rewrites.is_empty() {
                    return Ok(Vec::new());
                }
                return Err(SessionStoreError::Corrupted(id));
            };
            layout
                .rewrites
                .into_iter()
                .map(|rewrite| {
                    let parent_messages = history
                        .materialize_rewrite_parent(&rewrite.commit)
                        .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
                            id: id.clone(),
                            reason: format!("failed to materialize blob rewrite parent: {error}"),
                        })?
                        .messages;
                    let revision_messages = history
                        .materialize_rewrite_child(&rewrite.commit)
                        .map_err(|error| SessionStoreError::InvalidTranscriptRewrite {
                            id: id.clone(),
                            reason: format!("failed to materialize blob rewrite child: {error}"),
                        })?
                        .messages;
                    reconstruct_rewrite_record(
                        &id,
                        rewrite.commit,
                        parent_messages,
                        revision_messages,
                    )
                })
                .collect()
        })
        .await
    }

    async fn load_canonical_head(
        &self,
        id: &SessionId,
    ) -> Result<Option<SessionHead>, SessionStoreError> {
        let id = id.clone();
        // Head row ONLY: unlike `load_head`, a blob-only session gets `None`
        // rather than an O(document) synthesized head (no blob read at all).
        self.in_read_txn(move |tx| Ok(head_row_in_txn(tx, &id)?.map(|(head, _token)| head)))
            .await
    }

    async fn load_rewrite_commits(
        &self,
        id: &SessionId,
    ) -> Result<Vec<TranscriptRewriteCommit>, SessionStoreError> {
        let id = id.clone();
        self.in_read_txn(move |tx| {
            if let Some((head, _token)) = head_row_in_txn(tx, &id)? {
                // The commit half of the rewrite rows only (bounded by the
                // adopted count); no strand-body reads.
                return Ok(rewrite_rows_in_txn(tx, &id, head.rewrite_count)?
                    .into_iter()
                    .map(|row| row.commit)
                    .collect());
            }
            // Blob-only session: derive the commits from the frozen blob's
            // layout so the answer always equals `load_rewrites`' commits.
            // (Blob-only sessions are never served by the fast read path —
            // `load_canonical_head` is `None` — so this arm is contract
            // parity, not a hot path.)
            let Some(session) =
                load_session_snapshot_in_txn(tx, &id).map_err(into_session_store_error)?
            else {
                return Ok(Vec::new());
            };
            let (retained, _head) = retained_layout_for_blob_session(&session)?;
            Ok(retained
                .layout
                .rewrites
                .into_iter()
                .map(|rewrite| rewrite.commit)
                .collect())
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, SystemMessage, UserMessage,
    };
    use meerkat_core::{StopReason, TranscriptRewriteReason, TranscriptRewriteSelection};
    use tempfile::TempDir;

    /// #1551: the session store shares the hard-link refusal: a second name
    /// for an existing session database is refused typed, never opened.
    #[cfg(unix)]
    #[test]
    fn hard_linked_session_database_is_refused_typed() {
        let dir = TempDir::new().unwrap();
        let original = dir.path().join("sessions.sqlite3");
        drop(SqliteSessionStore::open(&original).unwrap());
        let linked = dir.path().join("linked-sessions.sqlite3");
        std::fs::hard_link(&original, &linked).unwrap();
        for name in [&original, &linked] {
            assert!(
                matches!(
                    SqliteSessionStore::open(name),
                    Err(StoreError::UnsupportedDatabaseFile { .. })
                ),
                "{}",
                name.display()
            );
        }
    }

    fn temp_store() -> (TempDir, SqliteSessionStore) {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        let store = SqliteSessionStore::open(&path).unwrap();
        (dir, store)
    }

    #[test]
    fn runtime_token_lookup_rechecks_the_row_in_each_transaction() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_heads(session_id TEXT PRIMARY KEY, cas_token TEXT)",
        )
        .unwrap();
        let id = SessionId::new();
        let tx = conn.transaction().unwrap();
        tx.execute(
            "INSERT INTO session_heads VALUES (?1, 'before')",
            params![id.to_string()],
        )
        .unwrap();
        {
            let mut read = stored_head_token_reader_for_runtime_in_txn(&tx);
            assert_eq!(read(&id).unwrap().as_deref(), Some("before"));
            assert_eq!(read(&SessionId::new()).unwrap(), None);
            assert_eq!(read(&id).unwrap().as_deref(), Some("before"));
        }
        tx.commit().unwrap();

        conn.execute("UPDATE session_heads SET cas_token = 'after'", [])
            .unwrap();
        let tx = conn.transaction().unwrap();
        let mut read = stored_head_token_reader_for_runtime_in_txn(&tx);
        assert_eq!(read(&id).unwrap().as_deref(), Some("after"));
        tx.execute("UPDATE session_heads SET cas_token = NULL", [])
            .unwrap();
        assert!(read(&id).is_err());
        tx.execute("DELETE FROM session_heads", []).unwrap();
        assert_eq!(read(&id).unwrap(), None);
        tx.execute("DROP TABLE session_heads", []).unwrap();
        assert!(read(&id).is_err());
    }

    /// The standalone conversion's seeding seam lays out a session this store
    /// holds no row for, with the head realm activation derives from it, and
    /// refuses typed when the store already holds a head row or a released
    /// blob row for that session.
    #[tokio::test]
    async fn runtime_seed_lays_out_an_absent_session_and_refuses_an_existing_row() {
        let (_dir, store) = temp_store();
        let mut session = Session::new();
        session.push(user("seeded from a runtime body"));
        let seed = session.clone();
        let (seeded, seeded_token) = store
            .in_write_txn(move |tx| seed_head_canonical_for_runtime_in_txn(tx, &seed))
            .await
            .expect("seed a session the store holds no row for");
        let id = session.id().clone();
        let (ensured, ensured_token) = store
            .in_write_txn(move |tx| {
                ensure_head_canonical_for_runtime_in_txn(tx, &id)?
                    .ok_or(SessionStoreError::NotFound(id))
            })
            .await
            .expect("the seeded head is the canonical runtime head");
        assert_eq!(seeded_token, ensured_token);
        assert_eq!(seeded.message_count, ensured.message_count);
        let loaded = store
            .load(session.id())
            .await
            .unwrap()
            .expect("the seeded session loads");
        assert_eq!(loaded.messages(), session.messages());

        let again = session.clone();
        let refusal = store
            .in_write_txn(move |tx| seed_head_canonical_for_runtime_in_txn(tx, &again))
            .await;
        assert!(
            matches!(
                &refusal,
                Err(SessionStoreError::Internal(detail)) if detail.contains("holds no row")
            ),
            "seeding over a head row: {refusal:?}"
        );

        let (_blob_dir, blob_store) = temp_store();
        let mut released = Session::new();
        released.push(user("held as a released blob row"));
        Connection::open(blob_store.path())
            .unwrap()
            .execute(
                "INSERT INTO sessions (
                     session_id, created_at_ms, updated_at_ms, message_count,
                     total_tokens, metadata_json, session_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    released.id().to_string(),
                    system_time_millis(released.created_at()),
                    system_time_millis(released.updated_at()),
                    1_i64,
                    0_i64,
                    "{}",
                    serde_json::to_vec(&released).unwrap(),
                ],
            )
            .unwrap();
        let blob = released.clone();
        let refusal = blob_store
            .in_write_txn(move |tx| seed_head_canonical_for_runtime_in_txn(tx, &blob))
            .await;
        assert!(
            matches!(
                &refusal,
                Err(SessionStoreError::Internal(detail)) if detail.contains("holds no row")
            ),
            "seeding over a released blob row: {refusal:?}"
        );
    }

    /// The standalone conversion's guard reads every session the store
    /// holds, each once: a seeded head row, a released blob row, and a blob
    /// row kept beside the head it migrated into.
    #[tokio::test]
    async fn held_session_ids_name_head_and_blob_sessions_once() {
        let (_dir, store) = temp_store();
        assert!(
            store
                .in_write_txn(held_session_ids_in_txn)
                .await
                .unwrap()
                .is_empty()
        );
        let mut seeded = Session::new();
        seeded.push(user("seeded from a runtime body"));
        let seed = seeded.clone();
        store
            .in_write_txn(move |tx| seed_head_canonical_for_runtime_in_txn(tx, &seed))
            .await
            .unwrap();
        let conn = Connection::open(store.path()).unwrap();
        let mut released_ids = Vec::new();
        for text in [
            "held as a released blob row",
            "migrated from a released blob row",
        ] {
            let mut released = Session::new();
            released.push(user(text));
            conn.execute(
                "INSERT INTO sessions (
                     session_id, created_at_ms, updated_at_ms, message_count,
                     total_tokens, metadata_json, session_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    released.id().to_string(),
                    system_time_millis(released.created_at()),
                    system_time_millis(released.updated_at()),
                    1_i64,
                    0_i64,
                    "{}",
                    serde_json::to_vec(&released).unwrap(),
                ],
            )
            .unwrap();
            released_ids.push(released.id().clone());
        }
        drop(conn);
        let migrated = released_ids[1].clone();
        let migrated_head = store
            .in_write_txn(move |tx| ensure_head_canonical_for_runtime_in_txn(tx, &migrated))
            .await
            .unwrap();
        assert!(migrated_head.is_some(), "the blob row migrates into a head");
        let blob_rows_kept: i64 = Connection::open(store.path())
            .unwrap()
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            blob_rows_kept, 2,
            "the migrated blob row stays beside its head"
        );

        let held = store.in_write_txn(held_session_ids_in_txn).await.unwrap();
        assert_eq!(
            held,
            BTreeSet::from([
                seeded.id().clone(),
                released_ids[0].clone(),
                released_ids[1].clone(),
            ])
        );
    }

    /// The retirement row a store keeps for `id`: its retired count and the
    /// persisted base bytes (its write time left out).
    fn retirement_row(path: &Path, id: &SessionId) -> Option<(i64, Vec<u8>)> {
        Connection::open(path)
            .unwrap()
            .query_row(
                "SELECT retired_count, base_json FROM session_transcript_retirements
                 WHERE session_id = ?1",
                params![id.to_string()],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                    ))
                },
            )
            .optional()
            .unwrap()
    }

    /// The rewrite generation indices a store keeps rows for.
    fn rewrite_row_indices(path: &Path, id: &SessionId) -> Vec<i64> {
        let conn = Connection::open(path).unwrap();
        let mut statement = conn
            .prepare(
                "SELECT rewrite_idx FROM session_rewrites WHERE session_id = ?1
                 ORDER BY rewrite_idx",
            )
            .unwrap();
        statement
            .query_map(params![id.to_string()], |row| row.get::<_, i64>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    /// `session` as the legacy blob row a WholeBlob store keeps.
    fn insert_whole_blob_row(path: &Path, session: &Session) {
        Connection::open(path)
            .unwrap()
            .execute(
                "INSERT INTO sessions (
                     session_id, created_at_ms, updated_at_ms, message_count,
                     total_tokens, metadata_json, session_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    session.id().to_string(),
                    system_time_millis(session.created_at()),
                    system_time_millis(session.updated_at()),
                    i64::try_from(session.messages().len()).unwrap(),
                    0_i64,
                    "{}",
                    serde_json::to_vec(session).unwrap(),
                ],
            )
            .unwrap();
    }

    /// A session whose compacted history holds images inline, as a
    /// 0.8.x-era host wrote them: each round's tool result carries two
    /// snapshots and is swallowed by the next compaction, which keeps the
    /// newest row.
    fn legacy_session_with_inline_images() -> Session {
        let image = |data: &str| meerkat_core::types::ContentBlock::Image {
            media_type: "image/jpeg".to_string(),
            data: meerkat_core::types::ImageData::Inline {
                data: data.to_string(),
            },
        };
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("start")));
        for (round, pair) in [["SlBFRyBh", "SlBFRyBi"], ["SlBFRyBj", "SlBFRyBk"]]
            .into_iter()
            .enumerate()
        {
            session.push(Message::tool_results(vec![
                meerkat_core::types::ToolResult::with_blocks(
                    format!("call-{round}"),
                    vec![image(pair[0]), image(pair[1])],
                    false,
                ),
            ]));
            session.push(Message::User(UserMessage::text(format!("round {round}"))));
            let end = session.messages().len() - 1;
            session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 0, end },
                    vec![Message::User(UserMessage::text("summary so far"))],
                    TranscriptRewriteReason::new("compaction"),
                    Some("test".to_string()),
                    None,
                )
                .unwrap();
        }
        session
    }

    fn head_row_count(path: &Path) -> i64 {
        Connection::open(path)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM session_heads", [], |row| row.get(0))
            .unwrap()
    }

    /// A store whose legacy blob row holds images inline in its compacted
    /// history refuses the store-wide activation, writing nothing. With its
    /// images staged into a blob store, the activation crosses it with them
    /// as blob references: the session keeps its transcript revision and
    /// holds no image inline. An activation whose stage misses an image
    /// refuses and writes nothing; once activated, the store stages nothing.
    #[tokio::test]
    async fn a_store_activation_crosses_a_legacy_session_with_its_staged_inline_images() {
        let (_dir, store) = temp_store();
        let session = legacy_session_with_inline_images();
        insert_whole_blob_row(store.path(), &session);

        let refused = store.activate_head_canonical_store().await;
        assert!(
            matches!(
                &refused,
                Err(SessionStoreError::InvalidTranscriptRewrite { reason, .. })
                    if reason.contains("carries inline media")
            ),
            "{refused:?}"
        );
        assert_eq!(head_row_count(store.path()), 0);
        let refused = store
            .activate_head_canonical_store_with_staged_images(&BTreeSet::new())
            .await;
        assert!(
            matches!(
                &refused,
                Err(SessionStoreError::InvalidTranscriptRewrite { reason, .. })
                    if reason.contains("did not store")
            ),
            "{refused:?}"
        );
        assert_eq!(head_row_count(store.path()), 0);

        let blobs = crate::MemoryBlobStore::new();
        let staged = store.stage_legacy_inline_images(&blobs).await.unwrap();
        assert_eq!(staged.len(), 4, "every distinct image is staged once");
        for blob_id in &staged {
            meerkat_core::BlobStore::get(&blobs, blob_id)
                .await
                .expect("the staged image is in the blob store");
        }
        let activation = store
            .activate_head_canonical_store_with_staged_images(&staged)
            .await
            .expect("the staged activation crosses the legacy session");
        let crossings = match activation {
            HeadCanonicalStoreActivation::Activated(crossings) => crossings,
            HeadCanonicalStoreActivation::NotApplicable => Vec::new(),
        };
        assert_eq!(crossings.len(), 1, "the store activates its one session");
        assert!(matches!(
            crossings[0],
            HeadCanonicalAuthorityCrossing::Converted(_)
        ));
        let activated = store
            .load(session.id())
            .await
            .unwrap()
            .expect("the activated session");
        let document = serde_json::to_string(&activated).unwrap();
        for data in ["SlBFRyBh", "SlBFRyBi", "SlBFRyBj", "SlBFRyBk"] {
            assert!(!document.contains(data), "{data} is still inline");
        }
        assert_eq!(
            activated.transcript_revision().unwrap(),
            session.transcript_revision().unwrap()
        );
        assert!(
            store
                .stage_legacy_inline_images(&blobs)
                .await
                .unwrap()
                .is_empty(),
            "an activated store has nothing to stage"
        );
        let again = match store.activate_head_canonical_store().await.unwrap() {
            HeadCanonicalStoreActivation::Activated(crossings) => crossings,
            HeadCanonicalStoreActivation::NotApplicable => Vec::new(),
        };
        assert!(
            matches!(
                again.first(),
                Some(HeadCanonicalAuthorityCrossing::AlreadyCurrent(_))
            ),
            "the store activates again with the session already current"
        );
    }

    /// A legacy blob session whose realtime projection holds staged text
    /// crosses into head-canonical authority. The crossing replays the
    /// projection's activation snapshot, whose items key their text by content
    /// index, and the text survives.
    #[tokio::test]
    async fn a_legacy_session_with_staged_realtime_text_crosses() {
        let (_dir, store) = temp_store();
        let session = session_with_realtime_text("before the call");
        assert_eq!(
            session
                .staged_realtime_assistant_segment_text("resp", "assistant", 0)
                .as_deref(),
            Some("partial answer")
        );
        insert_whole_blob_row(store.path(), &session);

        let crossing = store
            .cross_head_canonical_authority(session.id())
            .await
            .expect("the legacy session crosses");
        assert!(
            matches!(crossing, HeadCanonicalAuthorityCrossing::Converted(_)),
            "{crossing:?}"
        );
        let crossed = store
            .load(session.id())
            .await
            .unwrap()
            .expect("the crossed session");
        assert_eq!(
            crossed
                .staged_realtime_assistant_segment_text("resp", "assistant", 0)
                .as_deref(),
            Some("partial answer")
        );
        assert_eq!(
            crossed.transcript_revision().unwrap(),
            session.transcript_revision().unwrap()
        );
    }

    /// The realtime projection a session's WholeBlob document carries.
    fn whole_blob_realtime_state(session: &Session) -> serde_json::Value {
        serde_json::to_value(session).unwrap()["metadata"]["realtime_transcript_state"].clone()
    }

    /// A session whose realtime projection holds a spoken user transcript and
    /// a staged spoken assistant transcript.
    fn session_with_realtime_text(first: &str) -> Session {
        let mut session = Session::new();
        session.push(user(first));
        let _ = session.append_realtime_transcript_event(
            meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "hello".to_string(),
            },
        );
        let _ = session.append_realtime_transcript_event(
            meerkat_core::RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: "resp".to_string(),
                delta_id: "delta-1".to_string(),
                item_id: "assistant".to_string(),
                previous_item_id: Some("user".to_string()),
                content_index: 0,
                delta: "partial answer".to_string(),
            },
        );
        session
    }

    /// A session document Meerkat 0.9.3 wrote for one voice turn (a spoken
    /// user transcript and a spoken assistant reply, both kept in its realtime
    /// projection) crosses into head-canonical authority from 0.9.3's own
    /// bytes. After a cold reopen, its realtime projection equals the one
    /// 0.9.3 wrote, by value.
    #[tokio::test]
    async fn a_0_9_3_voice_session_crosses_with_its_realtime_projection() {
        const DOCUMENT: &[u8] =
            include_bytes!("../tests/fixtures/v0_9_3_realtime_voice_session/session.json");
        let written: serde_json::Value = serde_json::from_slice(DOCUMENT).unwrap();
        let session: Session = serde_json::from_slice(DOCUMENT).unwrap();
        let (dir, store) = temp_store();
        Connection::open(store.path())
            .unwrap()
            .execute(
                "INSERT INTO sessions (
                     session_id, created_at_ms, updated_at_ms, message_count,
                     total_tokens, metadata_json, session_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    session.id().to_string(),
                    system_time_millis(session.created_at()),
                    system_time_millis(session.updated_at()),
                    i64::try_from(session.messages().len()).unwrap(),
                    0_i64,
                    "{}",
                    DOCUMENT,
                ],
            )
            .unwrap();

        let crossing = store
            .cross_head_canonical_authority(session.id())
            .await
            .expect("the 0.9.3 voice session crosses");
        assert!(
            matches!(crossing, HeadCanonicalAuthorityCrossing::Converted(_)),
            "{crossing:?}"
        );
        drop(store);
        let reopened = SqliteSessionStore::open(dir.path().join("sessions.sqlite3")).unwrap();
        let crossed = reopened
            .load(session.id())
            .await
            .unwrap()
            .expect("the crossed session");
        assert_eq!(crossed.messages(), session.messages());
        assert!(!written["metadata"]["realtime_transcript_state"].is_null());
        assert_eq!(
            whole_blob_realtime_state(&crossed),
            written["metadata"]["realtime_transcript_state"]
        );
    }

    /// The store-wide activation crosses every legacy session, those whose
    /// realtime projection holds text included, in one transaction.
    #[tokio::test]
    async fn a_store_activation_crosses_legacy_sessions_with_realtime_text() {
        let (_dir, store) = temp_store();
        let plain = {
            let mut session = Session::new();
            session.push(user("no realtime here"));
            session
        };
        let voice = session_with_realtime_text("before the call");
        insert_whole_blob_row(store.path(), &plain);
        insert_whole_blob_row(store.path(), &voice);

        let crossings = match store
            .activate_head_canonical_store()
            .await
            .expect("the store activates")
        {
            HeadCanonicalStoreActivation::Activated(crossings) => crossings,
            HeadCanonicalStoreActivation::NotApplicable => Vec::new(),
        };
        assert_eq!(crossings.len(), 2);
        assert!(
            crossings
                .iter()
                .all(|crossing| matches!(crossing, HeadCanonicalAuthorityCrossing::Converted(_))),
            "{crossings:?}"
        );
        assert_eq!(head_row_count(store.path()), 2);
        let crossed = store
            .load(voice.id())
            .await
            .unwrap()
            .expect("the voice session");
        assert_eq!(
            whole_blob_realtime_state(&crossed),
            whole_blob_realtime_state(&voice)
        );
    }

    /// The standalone conversion's seeding seam lays out a session whose
    /// realtime projection holds text and activates its realtime component.
    #[tokio::test]
    async fn runtime_seed_lays_out_a_session_with_realtime_text() {
        let (_dir, store) = temp_store();
        let session = session_with_realtime_text("seeded from a runtime body");
        let seed = session.clone();
        store
            .in_write_txn(move |tx| seed_head_canonical_for_runtime_in_txn(tx, &seed))
            .await
            .expect("seed a session with realtime text");
        let loaded = store
            .load(session.id())
            .await
            .unwrap()
            .expect("the seeded session loads");
        assert_eq!(loaded.messages(), session.messages());
        assert_eq!(
            whole_blob_realtime_state(&loaded),
            whole_blob_realtime_state(&session)
        );
    }

    /// The head fields the transcript and its rewrite graph determine, which a
    /// converted head and an incrementally written head share.
    fn transcript_head_fields(head: &SessionHead) -> serde_json::Value {
        let value = serde_json::to_value(head).unwrap();
        serde_json::json!({
            "strand": value["strand"],
            "head_revision": value["head_revision"],
            "message_count": value["message_count"],
            "message_row_prefix": value["message_row_prefix"],
            "rewrite_count": value["rewrite_count"],
            "rewrite_prefix": value["rewrite_prefix"],
            "graph_prefix": value["graph_prefix"],
        })
    }

    /// Differential oracle: a session whose transcript graph
    /// retired its oldest occurrences converts, from its whole-blob document,
    /// into the rows an incremental head-canonical store keeps for the same
    /// compaction sequence: the retired base as the retirement row, rewrite
    /// rows only for the retained generations, and the same cold load,
    /// commits, records and refusal below the retention cut. The read-only
    /// head a legacy blob row synthesizes is the head its migration writes,
    /// and the converted rows keep retiring on the next compaction.
    #[tokio::test]
    async fn re_anchored_blob_converts_to_the_incremental_retirement_rows() {
        let (_incremental_dir, incremental_store) = temp_store();
        let retention = meerkat_core::TranscriptHistoryRetention::default();
        let session = rewrite_cycles_with_live_tail(&incremental_store, 7, Some(retention)).await;
        let id = session.id().clone();
        let history = session
            .validated_transcript_history_state()
            .unwrap()
            .expect("compacted history");
        assert_eq!(
            (
                history.state().commit_count(),
                history.state().retired_count()
            ),
            (7, 3)
        );
        let expected_retirement = Some((
            3,
            serde_json::to_vec(&history.state().retired_base().expect("retired base")).unwrap(),
        ));
        assert_eq!(
            retirement_row(incremental_store.path(), &id),
            expected_retirement
        );
        assert_eq!(
            rewrite_row_indices(incremental_store.path(), &id),
            vec![3, 4, 5, 6]
        );
        let incremental_view = incremental(&incremental_store);
        let incremental_commits = incremental_view.load_rewrite_commits(&id).await.unwrap();
        assert_eq!(incremental_commits.len(), 4);
        let incremental_records =
            serde_json::to_value(incremental_view.load_rewrites(&id).await.unwrap()).unwrap();
        let incremental_head = incremental_view
            .load_head(&id)
            .await
            .unwrap()
            .expect("head");
        let incremental_load = incremental_store
            .load(&id)
            .await
            .unwrap()
            .expect("incremental session");

        // The realm route: a legacy blob row, read through head synthesis
        // first, then migrated by the first head-canonical write.
        let (_blob_dir, blob_store) = temp_store();
        insert_whole_blob_row(blob_store.path(), &session);
        let blob_view = incremental(&blob_store);
        let synthesized = blob_view
            .load_head(&id)
            .await
            .unwrap()
            .expect("synthesized head");
        assert_eq!(
            blob_view.load_rewrite_commits(&id).await.unwrap(),
            incremental_commits,
            "synthesized commits"
        );
        assert_eq!(
            serde_json::to_value(blob_view.load_rewrites(&id).await.unwrap()).unwrap(),
            incremental_records,
            "synthesized records"
        );
        assert_eq!(
            blob_view
                .load_messages(&id, &synthesized.strand, 0..synthesized.message_count)
                .await
                .unwrap(),
            session.messages(),
            "synthesized rows"
        );
        let migrate_id = id.clone();
        let (migrated, migrated_token) = blob_store
            .in_write_txn(move |tx| {
                migrate_legacy_blob_in_txn(tx, &migrate_id, None)?
                    .ok_or(SessionStoreError::NotFound(migrate_id))
            })
            .await
            .expect("the realm migration lays out a re-anchored graph");
        assert_eq!(
            serde_json::to_value(&synthesized).unwrap(),
            serde_json::to_value(&migrated).unwrap(),
            "the synthesized head is the head the migration writes"
        );
        assert_eq!(
            session_head_cas_token(&synthesized).unwrap(),
            migrated_token
        );

        // The standalone conversion's route: the seeding seam.
        let (_seed_dir, seed_store) = temp_store();
        let seed = session.clone();
        let (seeded_head, _seeded_token) = seed_store
            .in_write_txn(move |tx| seed_head_canonical_for_runtime_in_txn(tx, &seed))
            .await
            .expect("the seed lays out a re-anchored graph");
        // Two head fields record the store's own logs rather than the session:
        // the row-lineage anchor (where cold row replay starts) and the
        // realtime component event prefix (the incremental store logged a
        // rebase per compaction, a conversion activates the component with
        // one snapshot event, as the whole-graph blob migration does).
        let without_store_logs = |head: &SessionHead| {
            let mut head = head.clone();
            head.row_lineage_anchor = None;
            head.realtime_event_prefix = None;
            serde_json::to_value(&head).unwrap()
        };
        assert_eq!(
            without_store_logs(&seeded_head),
            without_store_logs(&incremental_head),
            "the seeded head is the incremental head apart from the store logs"
        );

        for (route, store, head) in [
            ("realm migration", &blob_store, &migrated),
            ("seed", &seed_store, &seeded_head),
        ] {
            assert_eq!(
                retirement_row(store.path(), &id),
                expected_retirement,
                "{route}: retirement row"
            );
            assert_eq!(
                rewrite_row_indices(store.path(), &id),
                vec![3, 4, 5, 6],
                "{route}: retained rewrite rows"
            );
            assert_eq!(
                transcript_head_fields(head),
                transcript_head_fields(&incremental_head),
                "{route}: head"
            );
            let view = incremental(store);
            assert_eq!(
                view.load_rewrite_commits(&id).await.unwrap(),
                incremental_commits,
                "{route}: commits"
            );
            assert_eq!(
                serde_json::to_value(view.load_rewrites(&id).await.unwrap()).unwrap(),
                incremental_records,
                "{route}: records"
            );
            let loaded = store.load(&id).await.unwrap().expect("converted session");
            assert_eq!(
                serde_json::to_value(loaded.messages()).unwrap(),
                serde_json::to_value(incremental_load.messages()).unwrap(),
                "{route}: per-message JSON"
            );
            let loaded_history = loaded
                .validated_transcript_history_state()
                .unwrap()
                .expect("converted history");
            let incremental_history = incremental_load
                .validated_transcript_history_state()
                .unwrap()
                .expect("incremental history");
            assert_eq!(
                loaded_history.state().commits().collect::<Vec<_>>(),
                incremental_history.state().commits().collect::<Vec<_>>(),
                "{route}: commit list"
            );
            assert_eq!(loaded_history.state().retired_count(), 3, "{route}");
            assert_eq!(
                loaded_history.state().oldest_retained_revision(),
                incremental_history.state().oldest_retained_revision(),
                "{route}: oldest retained revision"
            );
            assert_eq!(
                loaded_history.state().rewrite_prefix(),
                incremental_history.state().rewrite_prefix(),
                "{route}: rewrite prefix"
            );
            assert_eq!(
                loaded_history.state().graph_prefix(),
                incremental_history.state().graph_prefix(),
                "{route}: rolling graph identity"
            );
            let retired_revision = incremental_history
                .state()
                .commit(0)
                .expect("first commit")
                .revision
                .clone();
            for (store_name, read) in [
                (
                    route,
                    loaded.retained_transcript_revision_rows(&retired_revision),
                ),
                (
                    "incremental",
                    incremental_load.retained_transcript_revision_rows(&retired_revision),
                ),
            ] {
                assert!(
                    matches!(&read, Err(error) if error.to_string().contains(incremental_history.state().oldest_retained_revision())),
                    "{store_name}: a retired revision refuses typed: {read:?}"
                );
            }
            let cut_id = id.clone();
            let below_cut = store
                .in_write_txn(move |tx| refuse_rows_below_retention_cut_in_txn(tx, &cut_id, 2))
                .await;
            assert!(
                matches!(
                    &below_cut,
                    Err(SessionStoreError::InvalidTranscriptRewrite { reason, .. })
                        if reason.contains("predates the stored transcript retention cut at 3")
                ),
                "{route}: rows below the cut refuse typed: {below_cut:?}"
            );
        }

        // Both stores keep retiring through the ordinary incremental path:
        // two more compactions, each retiring one more occurrence. Each store
        // follows its own live session (the one that drove it, and the one
        // cold-loaded from the conversion), fed the same messages. Each
        // store's rows stay exactly its live graph's, and each retirement row
        // chains from the previous one. Across the stores the transcript, the
        // retention and the commits match; only the commit times differ,
        // since each live session commits its own rewrite.
        let stores = [&incremental_store, &seed_store];
        let mut live = [
            session.clone(),
            seed_store.load(&id).await.unwrap().expect("seeded session"),
        ];
        let mut heads = [incremental_head.clone(), seeded_head.clone()];
        let mut previous_rows = [
            retirement_row(incremental_store.path(), &id).expect("incremental row"),
            retirement_row(seed_store.path(), &id).expect("seeded row"),
        ];
        for cycle in 0..2_usize {
            for turn in 0..2 {
                let message = user(&format!("continuation {cycle} turn {turn}"));
                for index in 0..2 {
                    live[index].push(message.clone());
                    let mutation = PreparedHeadCanonicalMutation::prepare(
                        &live[index],
                        Some(heads[index].clone()),
                    )
                    .expect("prepare ordinary turn");
                    incremental(stores[index])
                        .apply_prepared_head_canonical_mutation(&mutation)
                        .await
                        .expect("persist ordinary turn");
                    mutation
                        .acknowledge_session(&mut live[index], mutation.successor_head_token())
                        .expect("acknowledge ordinary turn");
                    heads[index] = mutation.successor_head().clone();
                }
            }
            let summary = user(&format!("continuation summary {cycle}"));
            let tail = user(&format!("continuation {cycle} live tail"));
            for index in 0..2 {
                let end = live[index].messages().len() - 1;
                live[index]
                    .commit_transcript_rewrite(
                        TranscriptRewriteSelection::MessageRange { start: 0, end },
                        vec![summary.clone()],
                        TranscriptRewriteReason::new("compaction"),
                        Some("unit-test".to_string()),
                        None,
                    )
                    .expect("commit rewrite");
                assert_eq!(live[index].retire_transcript_history(retention).unwrap(), 1);
                live[index].push(tail.clone());
                let rewrite = PreparedHeadCanonicalRewriteMutation::prepare(
                    &live[index],
                    heads[index].clone(),
                )
                .expect("prepare rewrite");
                incremental(stores[index])
                    .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                    .await
                    .expect("persist rewrite");
                rewrite
                    .acknowledge_physical_projection(
                        &mut live[index],
                        rewrite.successor_head_token(),
                    )
                    .expect("acknowledge rewrite");
                heads[index] = rewrite.successor_head().clone();
            }

            let first_retained = 4 + cycle;
            for index in 0..2 {
                let route = ["incremental", "converted"][index];
                let live_history = live[index]
                    .validated_transcript_history_state()
                    .unwrap()
                    .expect("live history");
                let row = retirement_row(stores[index].path(), &id).expect("retirement row");
                assert_eq!(
                    row,
                    (
                        i64::try_from(first_retained).unwrap(),
                        serde_json::to_vec(&live_history.state().retired_base().unwrap()).unwrap(),
                    ),
                    "{route} cycle {cycle}: the retirement row is the live graph's base"
                );
                let base: RetiredTranscriptGraphBase = serde_json::from_slice(&row.1).unwrap();
                let previous: RetiredTranscriptGraphBase =
                    serde_json::from_slice(&previous_rows[index].1).unwrap();
                assert_eq!(
                    base.retired_count(),
                    previous.retired_count() + 1,
                    "{route} cycle {cycle}: one more occurrence retired"
                );
                assert_eq!(
                    &base.retired().commits()[..previous.retired_count()],
                    previous.retired().commits(),
                    "{route} cycle {cycle}: the new base chains from the previous one"
                );
                assert_eq!(
                    rewrite_row_indices(stores[index].path(), &id),
                    (i64::try_from(first_retained).unwrap()
                        ..i64::try_from(first_retained + 4).unwrap())
                        .collect::<Vec<_>>(),
                    "{route} cycle {cycle}: retained rewrite rows"
                );
                let loaded = stores[index]
                    .load(&id)
                    .await
                    .unwrap()
                    .expect("continued session");
                assert_eq!(
                    serde_json::to_value(loaded.messages()).unwrap(),
                    serde_json::to_value(live[index].messages()).unwrap(),
                    "{route} cycle {cycle}: cold load"
                );
                let loaded_history = loaded
                    .validated_transcript_history_state()
                    .unwrap()
                    .expect("continued history");
                assert_eq!(
                    loaded_history.state().commits().collect::<Vec<_>>(),
                    live_history.state().commits().collect::<Vec<_>>(),
                    "{route} cycle {cycle}: commits"
                );
                assert_eq!(
                    loaded_history.state().rewrite_prefix(),
                    live_history.state().rewrite_prefix(),
                    "{route} cycle {cycle}: rewrite prefix"
                );
                assert_eq!(
                    loaded_history.state().graph_prefix(),
                    live_history.state().graph_prefix(),
                    "{route} cycle {cycle}: rolling graph identity"
                );
                previous_rows[index] = row;
            }
            let commits_apart_from_their_time = |session: &Session| {
                session
                    .validated_transcript_history_state()
                    .unwrap()
                    .expect("live history")
                    .state()
                    .commits()
                    .map(|commit| {
                        let mut commit = serde_json::to_value(commit).unwrap();
                        commit.as_object_mut().unwrap().remove("committed_at");
                        commit
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                serde_json::to_value(live[0].messages()).unwrap(),
                serde_json::to_value(live[1].messages()).unwrap(),
                "cycle {cycle}: the same transcript in both stores"
            );
            assert_eq!(
                commits_apart_from_their_time(&live[0]),
                commits_apart_from_their_time(&live[1]),
                "cycle {cycle}: the same commits in both stores"
            );
            assert_eq!(
                (heads[0].message_count, &heads[0].message_row_prefix),
                (heads[1].message_count, &heads[1].message_row_prefix),
                "cycle {cycle}: the same row lineage in both stores"
            );
        }
    }

    /// The durable-writer invariant for the session store, asserted through
    /// the constructor every surface calls. Read back over a connection the
    /// store did not configure, because journal mode belongs to the file: a
    /// rollback-journal session database would take a database-wide
    /// EXCLUSIVE lock for every write.
    #[test]
    fn production_session_store_open_leaves_the_database_in_wal() {
        let (_dir, store) = temp_store();
        let conn = meerkat_sqlite::open(store.path(), meerkat_sqlite::ConnectionProfile::ReadOnly)
            .expect("read-only reopen");
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .expect("journal_mode");
        assert_eq!(mode, "wal");
    }

    #[test]
    fn busy_writer_is_retried_with_per_store_policy() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("busy.sqlite3");
        let options = SqliteConnectionOptions {
            busy_timeout: Duration::from_millis(250),
        };
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let holder_path = path.clone();
        let holder = std::thread::spawn(move || {
            let mut connection = open_connection_with_options(&holder_path, options).unwrap();
            let transaction =
                begin_immediate_transaction_with_options(&mut connection, options).unwrap();
            locked_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(120));
            transaction.commit().unwrap();
        });
        locked_rx.recv().unwrap();

        let mut contender = open_connection_with_options(&path, options).unwrap();
        let transaction = begin_immediate_transaction_with_options(&mut contender, options)
            .expect("bounded busy retry should survive the concurrent writer");
        transaction.commit().unwrap();
        holder.join().unwrap();
    }

    #[test]
    fn ensure_schema_stamps_the_session_domain_ledger() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("schema.sqlite3");
        let mut conn = open_connection(&path).unwrap();
        ensure_schema(&mut conn).unwrap();
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, SESSION_STORE_DOMAIN.name).unwrap(),
            Some(SESSION_STORE_DOMAIN.supported_version())
        );
        // The DDL actually ran under the ledger.
        conn.query_row("SELECT COUNT(*) FROM session_heads", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
        conn.query_row("SELECT COUNT(*) FROM session_component_events", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
        for table in [
            "session_head_metadata_cells",
            "session_head_metadata_current",
            "session_head_metadata_states",
            "session_head_metadata_state_deltas",
            "session_head_metadata_refs",
            "session_head_metadata_head_lineage",
        ] {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        }
        let route_index: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master \
                 WHERE type = 'index' AND name = 'session_head_metadata_cells_route_key_idx'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            route_index, 1,
            "changed-cell collision checks require the covering route/key index"
        );
        let metadata_cell_columns = conn
            .prepare("PRAGMA table_info(session_head_metadata_cells)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            metadata_cell_columns,
            [
                "session_id",
                "metadata_key",
                "key_route",
                "exact_value_digest",
                "metadata_json",
                "created_at_ms",
            ],
            "metadata cells have one exact byte-derived identity column"
        );
    }

    /// The released 0.8.10 corpus database: this crate's byte copy of
    /// meerkat-runtime's corpus (see the fixture README), embedded so archived,
    /// sandboxed and published-package test runs need no source-tree path.
    const RELEASED_0810_CORPUS_DB: &[u8] =
        include_bytes!("../tests/fixtures/v0_8_10_released_corpus/sessions.sqlite3");

    #[tokio::test]
    async fn exact_released_0810_corpus_imports_and_fully_loads_current_session() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        std::fs::write(&path, RELEASED_0810_CORPUS_DB)
            .expect("write exact released 0.8.10 corpus database");

        let raw = open_connection(&path).unwrap();
        let raw_id = raw
            .query_row(
                "SELECT session_id FROM session_heads ORDER BY session_id LIMIT 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .expect("released corpus head identity");
        drop(raw);
        let id = SessionId::parse(&raw_id).expect("released corpus session identity");

        let store = SqliteSessionStore::open(&path)
            .expect("current store migrates the exact released 0.8.10 corpus");
        let session = store
            .load(&id)
            .await
            .expect("fully materialize migrated released session")
            .expect("released corpus session remains present");
        assert_eq!(session.version(), meerkat_core::SESSION_VERSION);
        assert_eq!(session.messages().len(), 5);
        assert!(
            !session
                .metadata()
                .contains_key("session_checkpoint_stamp_v1"),
            "the frozen importer must retire released checkpoint metadata"
        );
        assert!(
            !session
                .metadata()
                .contains_key("session_system_context_state"),
            "the frozen importer must adopt and retire released System context"
        );
        session
            .validated_transcript_history_state()
            .expect("imported transcript history must use the current validated wire");

        let head = IncrementalSessionStore::load_head(&store, &id)
            .await
            .expect("load migrated released head")
            .expect("released corpus head remains present");
        assert_eq!(
            head.version,
            meerkat_core::SESSION_ENVELOPE_BASELINE_VERSION
        );

        let migrated = open_connection(&path).unwrap();
        let (row_version, embedded_version, stored_token): (i64, u32, String) = migrated
            .query_row(
                "SELECT version, head_json, cas_token
                 FROM session_heads
                 WHERE session_id = ?1",
                params![id.to_string()],
                |row| {
                    let head_json = row.get::<_, JsonColumnBytes>(1)?.into_bytes();
                    let head: SessionHead =
                        serde_json::from_slice(&head_json).expect("decode migrated corpus head");
                    Ok((row.get(0)?, head.version, row.get(2)?))
                },
            )
            .expect("read migrated corpus head envelope");
        assert_eq!(
            row_version,
            i64::from(meerkat_core::SESSION_ENVELOPE_BASELINE_VERSION)
        );
        assert_eq!(
            embedded_version,
            meerkat_core::SESSION_ENVELOPE_BASELINE_VERSION
        );
        assert_eq!(
            stored_token,
            session_head_cas_token(&head).expect("migrated corpus head token")
        );
    }

    #[test]
    fn ensure_schema_refuses_a_future_domain_version() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("future.sqlite3");
        let mut conn = open_connection(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL)",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO meerkat_schema (domain, version) VALUES (?1, ?2)",
            params![
                SESSION_STORE_DOMAIN.name,
                SESSION_STORE_DOMAIN.supported_version() + 1
            ],
        )
        .unwrap();
        let err = ensure_schema(&mut conn).expect_err("future schema must be refused");
        assert!(
            matches!(err, StoreError::SchemaFromTheFuture { .. }),
            "unexpected error: {err:?}"
        );
    }

    #[tokio::test]
    async fn save_load_roundtrip() {
        let (_dir, store) = temp_store();
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("hello".to_string())));

        store.save(&session).await.unwrap();
        let loaded = store.load(session.id()).await.unwrap().unwrap();
        assert_eq!(loaded.id(), session.id());
        assert_eq!(loaded.messages().len(), 1);
    }

    #[tokio::test]
    async fn load_surfaces_corrupt_session_blob_as_serialization_error() {
        let (_dir, store) = temp_store();
        let session = Session::new();
        store.save(&session).await.unwrap();

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE sessions SET session_json = ?1 WHERE session_id = ?2",
            params![
                b"{ not a serialized Session".as_slice(),
                session.id().to_string()
            ],
        )
        .unwrap();

        let error = store
            .load(session.id())
            .await
            .expect_err("corrupt persisted Session bytes must fail load");
        assert!(
            matches!(error, SessionStoreError::Serialization(_)),
            "corrupt persisted Session bytes must remain a typed serialization error, got {error:?}"
        );
    }

    #[tokio::test]
    async fn list_is_ordered_by_updated_desc() {
        let (_dir, store) = temp_store();
        let first = Session::new();
        store.save(&first).await.unwrap();
        std::thread::sleep(Duration::from_millis(10));

        let second = Session::new();
        store.save(&second).await.unwrap();

        let sessions = store.list(SessionFilter::default()).await.unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id, *second.id());
        assert_eq!(sessions[1].id, *first.id());
    }

    #[tokio::test]
    async fn delete_removes_session() {
        let (_dir, store) = temp_store();
        let session = Session::new();
        store.save(&session).await.unwrap();
        store.delete(session.id()).await.unwrap();
        assert!(store.load(session.id()).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn reopen_reads_existing_data() {
        let (dir, store) = temp_store();
        let session = Session::new();
        store.save(&session).await.unwrap();

        let reopened = SqliteSessionStore::open(dir.path().join("sessions.sqlite3")).unwrap();
        assert!(reopened.load(session.id()).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn two_handles_share_same_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        let first = SqliteSessionStore::open(&path).unwrap();
        let second = SqliteSessionStore::open(&path).unwrap();

        let session = Session::new();
        first.save(&session).await.unwrap();
        let loaded = second.load(session.id()).await.unwrap();
        assert!(loaded.is_some());
    }

    #[tokio::test]
    async fn save_transcript_rewrite_rejects_stale_parent_after_intervening_save() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        let first = SqliteSessionStore::open(&path).unwrap();
        let second = SqliteSessionStore::open(&path).unwrap();

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("hello".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: "original".to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
        )));
        first.save(&session).await.unwrap();

        // A raw WholeBlob reload intentionally has no current exact
        // row-lineage authority. Keep two writers from the exact constructed
        // state so the rewrite itself is valid and this probe reaches the
        // store's stale-parent guard.
        let mut stale = session.clone();
        let mut newer = session.clone();
        newer.push(Message::User(UserMessage::text("intervening".to_string())));
        second.save(&newer).await.unwrap();

        let commit = stale
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::Text {
                        text: "replacement".to_string(),
                        meta: None,
                    }],
                    StopReason::EndTurn,
                ))],
                TranscriptRewriteReason::new("compaction"),
                Some("test".to_string()),
                None,
            )
            .unwrap();

        let err = first
            .save_transcript_rewrite(&stale, &commit)
            .await
            .expect_err("stale rewrite must not overwrite newer session state");
        assert!(
            matches!(err, SessionStoreError::TranscriptRevisionConflict { .. }),
            "unexpected error: {err}"
        );

        let saved = first.load(session.id()).await.unwrap().unwrap();
        assert_eq!(saved.messages().len(), newer.messages().len());
    }

    #[tokio::test]
    async fn authoritative_projection_expected_revision_rejects_stale_writer() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        let first = SqliteSessionStore::open(&path).unwrap();
        let second = SqliteSessionStore::open(&path).unwrap();

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("base".to_string())));
        first.save(&session).await.unwrap();
        let expected_revision = session.transcript_revision().unwrap();

        let mut newer = second.load(session.id()).await.unwrap().unwrap();
        newer.push(Message::User(UserMessage::text("newer".to_string())));
        second.save(&newer).await.unwrap();

        let mut stale_projection = session.clone();
        stale_projection.push(Message::User(UserMessage::text("stale".to_string())));
        let err = first
            .save_authoritative_projection_if_current_revision(
                &stale_projection,
                Some(expected_revision),
            )
            .await
            .expect_err("stale authoritative projection should be rejected");
        assert!(
            matches!(err, SessionStoreError::TranscriptContinuityViolation { .. }),
            "unexpected error: {err}"
        );

        let saved = first.load(session.id()).await.unwrap().unwrap();
        assert_eq!(saved.messages().len(), newer.messages().len());
        assert_eq!(
            saved.transcript_revision().unwrap(),
            newer.transcript_revision().unwrap()
        );
    }

    #[tokio::test]
    async fn delete_if_current_revision_only_deletes_matching_projection() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        let first = SqliteSessionStore::open(&path).unwrap();
        let second = SqliteSessionStore::open(&path).unwrap();

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("base".to_string())));
        first.save(&session).await.unwrap();
        let stale_token =
            meerkat_core::session_store::session_projection_cas_token(&session).unwrap();

        let mut newer = second.load(session.id()).await.unwrap().unwrap();
        newer.push(Message::User(UserMessage::text("newer".to_string())));
        second.save(&newer).await.unwrap();

        assert!(
            !first
                .delete_if_current_revision(session.id(), &stale_token)
                .await
                .unwrap()
        );
        assert!(first.load(session.id()).await.unwrap().is_some());

        let current_token =
            meerkat_core::session_store::session_projection_cas_token(&newer).unwrap();
        assert!(
            first
                .delete_if_current_revision(session.id(), &current_token)
                .await
                .unwrap()
        );
        assert!(first.load(session.id()).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn list_fails_closed_on_negative_durable_counter() {
        // Gate (row #238): a durable row carrying a negative message_count is
        // an impossible-state projection. list() must surface a typed error
        // rather than laundering it to usize::MAX. OLD behavior:
        // `usize::try_from(...).unwrap_or(usize::MAX)` returned a fabricated
        // count and list() succeeded.
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        let store = SqliteSessionStore::open(&path).unwrap();

        let session = Session::new();
        store.save(&session).await.unwrap();

        // Corrupt the derived counter column directly on disk.
        let conn = open_connection(&path).unwrap();
        conn.execute(
            "UPDATE sessions SET message_count = -1 WHERE session_id = ?1",
            params![session.id().to_string()],
        )
        .unwrap();
        drop(conn);

        let err = store
            .list(SessionFilter::default())
            .await
            .expect_err("list must fail closed on a negative durable counter");
        // Negative counters surface through the typed StoreError boundary,
        // not as usize::MAX.
        assert!(
            matches!(err, SessionStoreError::Internal(_)),
            "unexpected error: {err}"
        );

        // Canonical truth still recoverable from session_json via load().
        let loaded = store.load(session.id()).await.unwrap().unwrap();
        assert_eq!(loaded.id(), session.id());
    }

    /// A HeadCanonical session with a metadata key committed through the
    /// store, plus the prepared successor that changes the key.
    async fn committed_head_with_a_metadata_change(
        store: &SqliteSessionStore,
    ) -> (SessionId, PreparedHeadCanonicalMutation) {
        let mut session = Session::new();
        session.set_metadata("observed", serde_json::json!(1));
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        store
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("commit the root head");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge the root head");
        session.set_metadata("observed", serde_json::json!(2));
        let successor =
            PreparedHeadCanonicalMutation::prepare(&session, Some(root.successor_head().clone()))
                .expect("prepare the successor");
        (session.id().clone(), successor)
    }

    /// Commit `mutation` on a second connection when the armed read path
    /// fires its interleaving point.
    fn commit_on_a_second_connection(
        path: &Path,
        mutation: PreparedHeadCanonicalMutation,
    ) -> impl FnOnce() + Send + 'static {
        let path = path.to_path_buf();
        move || {
            let mut conn = open_connection(&path).expect("second connection");
            let tx = begin_immediate_transaction(&mut conn).expect("write transaction");
            let outcome = apply_prepared_head_canonical_mutation_in_txn(&tx, &mutation)
                .expect("concurrent successor commit");
            assert!(matches!(
                outcome,
                HeadCanonicalMutationApplyOutcome::Applied
            ));
            tx.commit().expect("commit the successor");
        }
    }

    /// A commit that lands between `list`'s head read and the metadata
    /// projection it attaches is not corruption: the listing reads one
    /// snapshot and reports the session as that snapshot holds it.
    #[tokio::test]
    async fn list_reads_one_snapshot_across_a_concurrent_commit() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        let store = SqliteSessionStore::open(&path).unwrap();
        let (id, successor) = committed_head_with_a_metadata_change(&store).await;
        let successor_token = successor.successor_head_token().to_string();
        head_read_interleaving::arm(&path, commit_on_a_second_connection(&path, successor));

        let listed = store
            .list(SessionFilter::default())
            .await
            .expect("a concurrent commit is not corruption");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        let head = store.load_head(&id).await.unwrap().unwrap();
        assert_eq!(
            session_head_cas_token(&head).unwrap(),
            successor_token,
            "the concurrent commit landed"
        );
    }

    /// A read of the store that a task was awaiting when it was aborted is
    /// counted by the task's store work owner until its blocking work has
    /// returned: the store's two transaction runners hand their work over
    /// through the claim-holding runner, which counts it. The listing is
    /// held on its blocking thread at the head read's interleaving point.
    #[tokio::test]
    async fn a_read_of_an_aborted_task_is_counted_by_its_owner_until_it_returns() {
        use meerkat_core::store_work::{StoreWorkOwner, with_store_work_owner};
        const HANG_GUARD: std::time::Duration = std::time::Duration::from_secs(10);
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        let store = SqliteSessionStore::open(&path).unwrap();
        let _ = committed_head_with_a_metadata_change(&store).await;
        let (entered, has_entered) = std::sync::mpsc::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        head_read_interleaving::arm(&path, move || {
            let _ = entered.send(());
            let _ = released.recv_timeout(HANG_GUARD);
        });
        let owner = StoreWorkOwner::new();
        let task = tokio::spawn(with_store_work_owner(owner.clone(), async move {
            store.list(SessionFilter::default()).await.map(|_| ())
        }));
        tokio::task::spawn_blocking(move || has_entered.recv_timeout(HANG_GUARD))
            .await
            .expect("the wait for the read's start returns")
            .expect("the listing reached its head read");
        assert_eq!(owner.in_flight(), 1, "counted while it runs");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(
            (
                owner.in_flight(),
                tokio::time::timeout(std::time::Duration::from_millis(50), owner.settled())
                    .await
                    .is_ok()
            ),
            (1, false),
            "still counted after its task was aborted"
        );
        release.send(()).expect("the read is still there");
        tokio::time::timeout(HANG_GUARD, owner.settled())
            .await
            .expect("the read returns once it is released");
        assert_eq!(owner.in_flight(), 0);
    }

    /// The same for `load_meta`.
    #[tokio::test]
    async fn load_meta_reads_one_snapshot_across_a_concurrent_commit() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        let store = SqliteSessionStore::open(&path).unwrap();
        let (id, successor) = committed_head_with_a_metadata_change(&store).await;
        let successor_token = successor.successor_head_token().to_string();
        head_read_interleaving::arm(&path, commit_on_a_second_connection(&path, successor));

        let meta = store
            .load_meta(&id)
            .await
            .expect("a concurrent commit is not corruption")
            .expect("the session exists");
        assert_eq!(meta.id, id);
        let head = store.load_head(&id).await.unwrap().unwrap();
        assert_eq!(
            session_head_cas_token(&head).unwrap(),
            successor_token,
            "the concurrent commit landed"
        );
    }

    /// The same for `load` and `load_head`: a commit that lands between the
    /// head read and the rows, metadata and token it names is not corruption.
    /// The `SessionStoreError::Corrupted` contract relies on this: a session
    /// read never returns it for a race with a writer.
    #[tokio::test]
    async fn load_and_load_head_read_one_snapshot_across_a_concurrent_commit() {
        for read in ["load", "load_head"] {
            let dir = TempDir::new().unwrap();
            let path = dir.path().join("sessions.sqlite3");
            let store = SqliteSessionStore::open(&path).unwrap();
            let (id, successor) = committed_head_with_a_metadata_change(&store).await;
            let successor_token = successor.successor_head_token().to_string();
            head_read_interleaving::arm(&path, commit_on_a_second_connection(&path, successor));

            if read == "load" {
                let loaded = store.load(&id).await;
                assert!(
                    loaded.is_ok(),
                    "{read}: a concurrent commit is not corruption: {:?}",
                    loaded.as_ref().err()
                );
                let loaded = loaded.expect("checked above").expect("the session exists");
                assert_eq!(loaded.id(), &id);
            } else {
                let head = store.load_head(&id).await;
                assert!(
                    head.is_ok(),
                    "{read}: a concurrent commit is not corruption: {:?}",
                    head.as_ref().err()
                );
                let head = head.expect("checked above").expect("the head exists");
                assert_eq!(head.id, id);
            }
            let head = store.load_head(&id).await.unwrap().unwrap();
            assert_eq!(
                session_head_cas_token(&head).unwrap(),
                successor_token,
                "{read}: the concurrent commit landed"
            );
        }
    }

    // -----------------------------------------------------------------------
    // Incremental session persistence (a downstream ask)
    // -----------------------------------------------------------------------

    fn user(text: &str) -> Message {
        Message::User(UserMessage::text(text.to_string()))
    }

    fn incremental(store: &SqliteSessionStore) -> Arc<dyn IncrementalSessionStore> {
        let store = SqliteSessionStore::open(store.path()).unwrap();
        Arc::new(store)
            .as_incremental()
            .expect("sqlite store must expose the incremental capability")
    }

    fn prepared_root_with_metadata(
        key: &str,
        value: serde_json::Value,
    ) -> (Session, PreparedHeadCanonicalMutation) {
        let mut session = Session::new();
        session.set_metadata(key, value);
        session.push(user("root"));
        let mutation = PreparedHeadCanonicalMutation::prepare_root(&session)
            .expect("prepare rooted HeadCanonical mutation");
        (session, mutation)
    }

    #[tokio::test]
    async fn inline_restore_avoids_reencoding_metadata_for_an_extra_head_token() {
        let (_dir, store) = temp_store();
        let inc = incremental(&store);
        for with_metadata in [false, true] {
            let mut session = Session::new();
            session.push(user("first"));
            session.push(user("second"));
            if with_metadata {
                session.set_metadata("note", serde_json::Value::String("x".repeat(65536)));
            }
            let head = seed_incremental(&inc, &session).await;
            store
                .in_read_txn(move |tx| {
                    let replay = replay_head_canonical_rows_in_txn(
                        tx,
                        &head,
                        HeadMetadataProjectionOwner::PhysicalHead,
                    )?;
                    assert_eq!(replay.verify_flat_rows, with_metadata);
                    Ok(())
                })
                .await
                .expect("replay inline rows");
            let loaded = store.load(session.id()).await.unwrap().unwrap();
            assert_eq!(loaded.messages(), session.messages());
            assert_eq!(loaded.metadata(), session.metadata());
        }
    }

    #[tokio::test]
    async fn inline_head_checks_its_row_prefix_even_when_the_anchor_bytes_match() {
        let (_dir, store) = temp_store();
        let mut session = Session::new();
        session.push(user("root"));
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        store
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        store.save(&session).await.expect("write inline head");

        let (mut head, _) = one_verification_reads(&store, session.id()).await;
        assert!(head.realtime_event_prefix.is_none());
        assert_eq!(head.rewrite_count, 0);
        // Leave both the physical rows and their flat anchor commitment
        // intact. Only the two matching operation prefixes are wrong.
        let row = serde_json::to_vec(&user("other")).expect("other row");
        let other =
            SessionMessageRowPrefixAccumulator::from_serialized_rows(&[row]).expect("other prefix");
        let mut wire = serde_json::to_value(&head.row_lineage_anchor).expect("anchor json");
        wire["prefix"] = serde_json::to_value(&other).expect("prefix json");
        head.row_lineage_anchor = Some(serde_json::from_value(wire).expect("anchor"));
        head.message_row_prefix = Some(other);
        assert!(head_has_current_row_lineage_anchor(&head).expect("current anchor"));
        let token = session_head_cas_token(&head).expect("consistent head token");
        store
            .in_read_txn(move |tx| {
                assert!(matches!(
                    materialize_slim_in_txn(tx, &head.id, &head, &token),
                    Err(SessionStoreError::Corrupted(id)) if id == head.id
                ));
                Ok(())
            })
            .await
            .expect("reject divergent row prefix");
    }

    #[tokio::test]
    async fn head_canonical_roundtrip_preserves_ordered_system_rows_exactly() {
        let (_dir, store) = temp_store();
        let incremental = incremental(&store);
        let mut session = Session::new();
        session.push(Message::System(SystemMessage::new("")));
        session.push(user("between"));
        session.push(Message::System(SystemMessage::new(" \t\n")));
        session.push(Message::System(SystemMessage::new("duplicate")));
        session.push(Message::System(SystemMessage::new("duplicate")));
        let expected = session.messages().to_vec();

        let root =
            PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare exact rows");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist exact rows");

        let loaded = store
            .load(session.id())
            .await
            .expect("load exact rows")
            .expect("session exists");
        assert_eq!(loaded.messages(), expected);
        let connection = open_connection(store.path()).expect("open store");
        let component_rows: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM session_component_events WHERE session_id = ?1",
                params![session.id().to_string()],
                |row| row.get(0),
            )
            .expect("count component rows");
        assert_eq!(
            component_rows, 0,
            "ordinary System rows must not mint out-of-band component events"
        );
    }

    /// A session saved whole through the plain store API, as a pre-0.9 build
    /// or a non-runtime service sharing this store saves it, has no canonical
    /// head. The first runtime commit cannot adopt it and is refused, and the
    /// refusal names that cause.
    #[tokio::test]
    async fn a_runtime_root_over_a_session_saved_outside_the_runtime_names_the_cause() {
        let (_dir, store) = temp_store();
        let mut session = Session::new();
        session.push(user("saved by a non-runtime service"));
        store
            .save(&session)
            .await
            .expect("the plain save writes the whole session");
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        let error = incremental(&store)
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect_err("a whole session without a canonical head is not adopted");
        assert!(
            matches!(error, SessionStoreError::TranscriptRevisionConflict { .. }),
            "{error:?}"
        );
        let message = error.to_string();
        assert!(
            message.contains("saved outside the runtime"),
            "the refusal names the cause: {message}"
        );
        assert!(
            message.contains("a non-runtime service sharing this SQLite session store"),
            "the refusal names the sharing service: {message}"
        );
        assert!(
            store
                .load(session.id())
                .await
                .expect("load after the refusal")
                .is_some_and(|loaded| loaded.messages() == session.messages()),
            "the refused session's data stays intact"
        );
    }

    #[tokio::test]
    async fn incremental_trait_applies_prepared_mutation_atomically_and_returns_exact_token() {
        let (_dir, store) = temp_store();
        let (_session, root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": 1}));
        let incremental = incremental(&store);
        assert_eq!(
            incremental
                .apply_prepared_head_canonical_mutation(&root)
                .await
                .unwrap(),
            root.successor_head_token()
        );
        assert_eq!(
            incremental
                .apply_prepared_head_canonical_mutation(&root)
                .await
                .expect("exact reply-loss retry"),
            root.successor_head_token()
        );
    }

    #[tokio::test]
    async fn canonical_empty_root_is_the_only_zero_mutation_initial_metadata_state() {
        let (_dir, store) = temp_store();
        let mut session = Session::new();
        session.push(user("empty metadata root"));
        let root = PreparedHeadCanonicalMutation::prepare_root(&session)
            .expect("prepare canonical empty root");
        let identity = root
            .successor_head()
            .metadata_identity()
            .expect("authenticated metadata identity");
        assert!(identity.is_canonical_empty());
        assert!(root.metadata_projection().mutations().is_empty());
        let persisted = root.clone();
        let _ = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &persisted))
            .await
            .unwrap();
        let exact_retry = root.clone();
        let _ = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &exact_retry))
            .await
            .expect("canonical empty root must be exactly retryable");
    }

    /// The body-free current-head proof keeps every head-row check
    /// `materialize_head` runs: a moved head is a revision conflict, a
    /// missing head is `NotFound`, and a stored CAS token that no longer
    /// matches the token recomputed from the stored head is `Corrupted`
    /// (as `load_head` also refuses it: session envelope v4 checks the
    /// stored token on load).
    #[tokio::test]
    async fn verify_current_head_keeps_the_materialize_head_row_checks() {
        let (_dir, store) = temp_store();
        let (mut session, root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": 1}));
        let persisted = root.clone();
        let _ = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &persisted))
            .await
            .unwrap();
        root.acknowledge_session(&mut session, root.successor_head_token())
            .unwrap();
        let current = incremental(&store)
            .load_head(session.id())
            .await
            .unwrap()
            .unwrap();
        incremental(&store)
            .verify_current_head(&current)
            .await
            .expect("the current head verifies");

        let mut absent = current.clone();
        absent.id = SessionId::new();
        assert!(matches!(
            incremental(&store).verify_current_head(&absent).await,
            Err(SessionStoreError::NotFound(id)) if id == absent.id
        ));

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_heads SET cas_token = 'not-the-recomputed-token' WHERE session_id = ?1",
            params![session.id().to_string()],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            incremental(&store).load_head(session.id()).await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        assert!(matches!(
            incremental(&store).verify_current_head(&current).await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        assert!(matches!(
            incremental(&store).materialize_head(&current).await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_heads SET cas_token = ?2 WHERE session_id = ?1",
            params![
                session.id().to_string(),
                session_head_cas_token(&current).unwrap()
            ],
        )
        .unwrap();
        drop(conn);

        session.push(user("ordinary delta"));
        let successor =
            PreparedHeadCanonicalMutation::prepare(&session, Some(current.clone())).unwrap();
        let persisted = successor.clone();
        let _ = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &persisted))
            .await
            .unwrap();
        assert!(matches!(
            incremental(&store).verify_current_head(&current).await,
            Err(SessionStoreError::TranscriptRevisionConflict { .. })
        ));
        incremental(&store)
            .verify_current_head(successor.successor_head())
            .await
            .expect("the successor is the current head");
    }

    #[tokio::test]
    async fn authenticated_per_key_metadata_is_compact_hot_and_complete_cold() {
        let (_dir, store) = temp_store();
        let (mut session, root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": 1}));
        let persisted = root.clone();
        let _ = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &persisted))
            .await
            .unwrap();
        root.acknowledge_session(&mut session, root.successor_head_token())
            .unwrap();

        let compact = incremental(&store)
            .load_head(session.id())
            .await
            .unwrap()
            .unwrap();
        assert!(compact.metadata_identity().is_some());
        assert!(
            compact.metadata_projection().is_none(),
            "ordinary load_head must not parse/hash metadata cells"
        );
        let materialized = incremental(&store)
            .materialize_head(&compact)
            .await
            .expect("explicit current-head materialization");
        assert_eq!(
            materialized.session().metadata().get("application"),
            Some(&serde_json::json!({"value": 1}))
        );
        assert!(materialized.head().realtime_event_prefix.is_some());
        session.push(user("ordinary delta"));
        let successor =
            PreparedHeadCanonicalMutation::prepare(&session, Some(compact.clone())).unwrap();
        assert_eq!(
            successor
                .predecessor_head()
                .and_then(SessionHead::metadata_identity),
            successor.successor_head().metadata_identity(),
            "ordinary transcript deltas must retain metadata identity"
        );
        let persisted = successor.clone();
        let _ = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &persisted))
            .await
            .unwrap();
        assert!(matches!(
            incremental(&store).materialize_head(&compact).await,
            Err(SessionStoreError::TranscriptRevisionConflict { .. })
        ));
        let stable_successor = successor.successor_head().clone();
        store
            .in_write_txn(move |tx| {
                let current = head_row_in_txn(tx, &stable_successor.id)?
                    .ok_or_else(|| SessionStoreError::NotFound(stable_successor.id.clone()))?;
                let before = tx
                    .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                let stable_token = session_head_cas_token(&stable_successor)?;
                reconcile_head_metadata_transition_in_txn(
                    tx,
                    Some(&current.0),
                    Some(&current.1),
                    &stable_successor,
                    &stable_token,
                )?;
                let after = tx
                    .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                assert_eq!(
                    after, before,
                    "same physical owner/digest must be a literal no-write path"
                );
                Ok(())
            })
            .await
            .unwrap();

        let loaded = store.load(session.id()).await.unwrap().unwrap();
        assert_eq!(
            loaded.metadata().get("application"),
            Some(&serde_json::json!({"value": 1}))
        );
        let meta = store.load_meta(session.id()).await.unwrap().unwrap();
        assert_eq!(
            meta.metadata.get("application"),
            Some(&serde_json::json!({"value": 1}))
        );
        let listed = store.list(SessionFilter::default()).await.unwrap();
        assert_eq!(
            listed[0].metadata.get("application"),
            Some(&serde_json::json!({"value": 1}))
        );

        let conn = open_connection(store.path()).unwrap();
        let inventory: (i64, i64, i64, i64, i64, i64, i64) = conn
            .query_row(
                r"
                SELECT
                    (SELECT COUNT(*) FROM session_head_metadata_cells
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_current
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_states
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_state_deltas
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_refs
                     WHERE session_id = ?1 AND owner = 'physical_head'),
                    (SELECT COUNT(*) FROM session_head_metadata_refs
                     WHERE session_id = ?1 AND owner = 'runtime_boundary'),
                    (SELECT COUNT(*) FROM session_head_metadata_head_lineage
                     WHERE session_id = ?1)
                ",
                params![session.id().to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            inventory,
            (1, 1, 1, 1, 1, 0, 1),
            "an unchanged metadata root must reuse its one cell/state/delta/lineage"
        );
    }

    #[tokio::test]
    async fn metadata_reachability_bounds_owner_states_and_direct_retry_witness() {
        let (_dir, store) = temp_store();
        let (mut session, root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": 1}));
        let persisted = root.clone();
        let _ = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &persisted))
            .await
            .unwrap();
        root.acknowledge_session(&mut session, root.successor_head_token())
            .unwrap();
        let runtime_boundary = root.successor_head().clone();
        let unretained = runtime_boundary.clone();
        assert!(matches!(
            store
                .in_read_txn(move |tx| {
                    verify_runtime_boundary_head_canonical_in_txn(tx, &unretained)
                })
                .await,
            Err(SessionStoreError::Corrupted(_))
        ));
        store
            .in_write_txn(move |tx| {
                retain_runtime_boundary_head_metadata_in_txn(tx, &runtime_boundary)
            })
            .await
            .unwrap();
        let stable_runtime_boundary = root.successor_head().clone();
        store
            .in_write_txn(move |tx| {
                let before = tx
                    .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                retain_runtime_boundary_head_metadata_in_txn(tx, &stable_runtime_boundary)?;
                let after = tx
                    .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                assert_eq!(
                    after, before,
                    "same runtime owner/digest must be a literal no-write path"
                );
                Ok(())
            })
            .await
            .unwrap();

        session.set_metadata("application", serde_json::json!({"value": 2}));
        let observed = incremental(&store)
            .load_head(session.id())
            .await
            .unwrap()
            .unwrap();
        let successor = PreparedHeadCanonicalMutation::prepare(&session, Some(observed)).unwrap();
        let persisted = successor.clone();
        let _ = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &persisted))
            .await
            .unwrap();

        let conn = open_connection(store.path()).unwrap();
        let divergent: (i64, i64, i64, i64, i64, i64, i64) = conn
            .query_row(
                r"
                SELECT
                    (SELECT COUNT(*) FROM session_head_metadata_cells
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_current
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_states
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_state_deltas
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_refs
                     WHERE session_id = ?1 AND owner = 'physical_head'),
                    (SELECT COUNT(*) FROM session_head_metadata_refs
                     WHERE session_id = ?1 AND owner = 'runtime_boundary'),
                    (SELECT COUNT(*) FROM session_head_metadata_head_lineage
                     WHERE session_id = ?1)
                ",
                params![session.id().to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            divergent,
            (2, 1, 2, 2, 1, 1, 2),
            "divergent physical/runtime owners must retain both authenticated transitions"
        );
        drop(conn);
        let exact_retry = root.clone();
        store
            .in_read_txn(move |tx| {
                verify_prepared_head_canonical_rows_for_exact_retry_in_txn(tx, &exact_retry)
            })
            .await
            .expect("runtime-retained predecessor rows must remain exactly retryable");

        let new_runtime_boundary = successor.successor_head().clone();
        store
            .in_write_txn(move |tx| {
                retain_runtime_boundary_head_metadata_in_txn(tx, &new_runtime_boundary)
            })
            .await
            .unwrap();
        let conn = open_connection(store.path()).unwrap();
        let converged: (i64, i64, i64, i64, i64, i64, i64) = conn
            .query_row(
                r"
                SELECT
                    (SELECT COUNT(*) FROM session_head_metadata_cells
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_current
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_states
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_state_deltas
                     WHERE session_id = ?1),
                    (SELECT COUNT(*) FROM session_head_metadata_refs
                     WHERE session_id = ?1 AND owner = 'physical_head'),
                    (SELECT COUNT(*) FROM session_head_metadata_refs
                     WHERE session_id = ?1 AND owner = 'runtime_boundary'),
                    (SELECT COUNT(*) FROM session_head_metadata_head_lineage
                     WHERE session_id = ?1)
                ",
                params![session.id().to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            converged,
            (2, 1, 2, 1, 1, 1, 1),
            "convergence must retain only the current state and its direct retry witness"
        );
        drop(conn);
        assert!(
            store.delete(session.id()).await.is_err(),
            "session deletion must not strand a retained runtime boundary"
        );
        let session_id = session.id().clone();
        store
            .in_write_txn(move |tx| clear_runtime_boundary_head_metadata_in_txn(tx, &session_id))
            .await
            .unwrap();
        store.delete(session.id()).await.unwrap();
        let conn = open_connection(store.path()).unwrap();
        for table in [
            "session_head_metadata_cells",
            "session_head_metadata_current",
            "session_head_metadata_states",
            "session_head_metadata_state_deltas",
            "session_head_metadata_refs",
            "session_head_metadata_head_lineage",
        ] {
            let retained: i64 = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE session_id = ?1"),
                    params![session.id().to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(retained, 0, "table {table} must be cleared by delete");
        }
    }

    #[tokio::test]
    async fn standalone_one_hot_metadata_mutations_keep_two_cells_and_one_retry_delta() {
        let (_dir, store) = temp_store();
        let mut session = Session::new();
        session.set_metadata("hot", serde_json::json!({"value": 0}));
        session.set_metadata(
            "large-cold",
            serde_json::json!({"payload": "x".repeat(16_384)}),
        );
        session.push(user("root"));
        let root = PreparedHeadCanonicalMutation::prepare_root(&session)
            .expect("prepare rooted HeadCanonical mutation");
        let persisted_root = root.clone();
        let root_outcome = store
            .in_write_txn(move |tx| {
                apply_prepared_head_canonical_mutation_in_txn(tx, &persisted_root)
            })
            .await
            .unwrap();
        assert_eq!(
            root_outcome,
            HeadCanonicalMutationApplyOutcome::Applied,
            "the initial rooted mutation must be installed"
        );
        root.acknowledge_session(&mut session, root.successor_head_token())
            .unwrap();

        for value in 1..=16 {
            session.set_metadata("hot", serde_json::json!({"value": value}));
            let observed = incremental(&store)
                .load_head(session.id())
                .await
                .unwrap()
                .unwrap();
            let successor =
                PreparedHeadCanonicalMutation::prepare(&session, Some(observed)).unwrap();
            assert_eq!(
                successor.metadata_projection().mutations().len(),
                1,
                "one hot-key update must carry exactly one authenticated mutation"
            );
            let persisted = successor.clone();
            let successor_outcome = store
                .in_write_txn(move |tx| {
                    apply_prepared_head_canonical_mutation_in_txn(tx, &persisted)
                })
                .await
                .unwrap();
            assert_eq!(
                successor_outcome,
                HeadCanonicalMutationApplyOutcome::Applied,
                "each new hot-key mutation must advance the canonical head"
            );
            successor
                .acknowledge_session(&mut session, successor.successor_head_token())
                .unwrap();

            let exact_retry = successor.clone();
            let retry_outcome = store
                .in_write_txn(move |tx| {
                    apply_prepared_head_canonical_mutation_in_txn(tx, &exact_retry)
                })
                .await
                .expect("the latest changed-cell bytes, proof, state, and lineage must re-prove");
            assert_eq!(
                retry_outcome,
                HeadCanonicalMutationApplyOutcome::AlreadyApplied,
                "an exact retry must re-prove the existing successor without rewriting it"
            );

            let conn = open_connection(store.path()).unwrap();
            let bounded: (i64, i64, i64, i64, i64, i64, i64) = conn
                .query_row(
                    r"
                    SELECT
                        (SELECT COUNT(*) FROM session_head_metadata_cells
                         WHERE session_id = ?1),
                        (SELECT COUNT(*) FROM session_head_metadata_current
                         WHERE session_id = ?1),
                        (SELECT COUNT(*) FROM session_head_metadata_states
                         WHERE session_id = ?1),
                        (SELECT COUNT(*) FROM session_head_metadata_state_deltas
                         WHERE session_id = ?1),
                        (SELECT COUNT(*) FROM session_head_metadata_refs
                         WHERE session_id = ?1 AND owner = 'physical_head'),
                        (SELECT COUNT(*) FROM session_head_metadata_refs
                         WHERE session_id = ?1 AND owner = 'runtime_boundary'),
                        (SELECT COUNT(*) FROM session_head_metadata_head_lineage
                         WHERE session_id = ?1)
                    ",
                    params![session.id().to_string()],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                            row.get(6)?,
                        ))
                    },
                )
                .unwrap();
            assert_eq!(
                bounded,
                (3, 2, 2, 1, 1, 0, 1),
                "a standalone store must keep one cold cell plus current+retry hot versions"
            );
        }

        session.push(user("metadata-stable transcript delta"));
        let observed = incremental(&store)
            .load_head(session.id())
            .await
            .unwrap()
            .unwrap();
        let stable = PreparedHeadCanonicalMutation::prepare(&session, Some(observed)).unwrap();
        assert!(stable.metadata_projection().mutations().is_empty());
        let stable = stable.clone();
        store
            .in_write_txn(move |tx| {
                let before = tx
                    .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                reconcile_head_metadata_transition_in_txn(
                    tx,
                    stable.predecessor_head(),
                    stable.predecessor_head_token(),
                    stable.successor_head(),
                    stable.successor_head_token(),
                )?;
                let after = tx
                    .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                assert_eq!(
                    after, before,
                    "zero-dirty metadata must produce no SQLite metadata change and therefore no metadata WAL record"
                );
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn retained_runtime_boundary_verifies_exact_prefix_after_same_strand_append() {
        let (_dir, store) = temp_store();
        let (mut session, root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": 1}));
        let persisted_root = root.clone();
        let _ = store
            .in_write_txn(move |tx| {
                apply_prepared_head_canonical_mutation_in_txn(tx, &persisted_root)
            })
            .await
            .expect("persist root");
        let runtime_boundary = root.successor_head().clone();
        let retained_boundary = runtime_boundary.clone();
        store
            .in_write_txn(move |tx| {
                retain_runtime_boundary_head_metadata_in_txn(tx, &retained_boundary)
            })
            .await
            .expect("retain runtime boundary metadata");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");

        session.push(user("later physical append"));
        let observed = incremental(&store)
            .load_head(session.id())
            .await
            .expect("load root head")
            .expect("root head exists");
        let append = PreparedHeadCanonicalMutation::prepare(&session, Some(observed))
            .expect("prepare append");
        incremental(&store)
            .apply_prepared_head_canonical_mutation(&append)
            .await
            .expect("persist append");

        let boundary_for_read = runtime_boundary.clone();
        let verified = store
            .in_read_txn(move |tx| {
                verify_runtime_boundary_head_canonical_in_txn(tx, &boundary_for_read)
            })
            .await
            .expect("retained boundary prefix must remain independently verifiable");
        assert_eq!(verified.session().messages(), &session.messages()[..1]);

        let connection = open_connection(store.path()).expect("open store");
        let corrupted_row =
            serde_json::to_vec(&user("corrupted retained prefix")).expect("serialize corruption");
        connection
            .execute(
                r"
                UPDATE session_strand_messages
                SET message_json = ?3
                WHERE session_id = ?1 AND strand = ?2 AND seq = 0
                ",
                params![
                    session.id().to_string(),
                    runtime_boundary.strand.as_str(),
                    corrupted_row,
                ],
            )
            .expect("corrupt retained prefix row");
        drop(connection);
        let boundary_for_corruption_check = runtime_boundary.clone();
        let error = store
            .in_read_txn(move |tx| {
                verify_runtime_boundary_head_canonical_in_txn(tx, &boundary_for_corruption_check)
            })
            .await
            .expect_err("corrupt retained prefix must fail closed");
        assert!(
            matches!(
                error,
                SessionStoreError::Corrupted(ref id)
                    | SessionStoreError::TranscriptContinuityViolation { ref id, .. }
                    if id == session.id()
            ),
            "unexpected retained-prefix corruption error: {error:?}"
        );
    }

    #[tokio::test]
    async fn corrupted_metadata_cell_fails_cold_reads_as_corruption() {
        let (_dir, store) = temp_store();
        let (session, root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": 1}));
        let initial = root.clone();
        let initial_outcome = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &initial))
            .await
            .unwrap();
        assert_eq!(
            initial_outcome,
            HeadCanonicalMutationApplyOutcome::Applied,
            "the fixture root must be installed before its metadata cell is corrupted"
        );
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            r"
            UPDATE session_head_metadata_cells
            SET metadata_json = X'7B7D'
            WHERE session_id = ?1
            ",
            params![session.id().to_string()],
        )
        .unwrap();
        drop(conn);

        let error = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &root))
            .await
            .expect_err("exact retry must byte-compare its physical metadata cell");
        assert!(matches!(error, SessionStoreError::Corrupted(id) if id == *session.id()));
        assert!(matches!(
            store.load(session.id()).await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        assert!(matches!(
            store.load_meta(session.id()).await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
    }

    #[tokio::test]
    async fn exact_retry_recomputes_the_retained_predecessor_cell_bytes() {
        let (_dir, store) = temp_store();
        let (mut session, root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": 1}));
        let persisted_root = root.clone();
        let root_outcome = store
            .in_write_txn(move |tx| {
                apply_prepared_head_canonical_mutation_in_txn(tx, &persisted_root)
            })
            .await
            .unwrap();
        assert_eq!(
            root_outcome,
            HeadCanonicalMutationApplyOutcome::Applied,
            "the predecessor fixture must be installed"
        );
        let runtime_root = root.successor_head().clone();
        store
            .in_write_txn(move |tx| retain_runtime_boundary_head_metadata_in_txn(tx, &runtime_root))
            .await
            .unwrap();
        root.acknowledge_session(&mut session, root.successor_head_token())
            .unwrap();

        session.set_metadata("application", serde_json::json!({"value": 2}));
        let observed = incremental(&store)
            .load_head(session.id())
            .await
            .unwrap()
            .unwrap();
        let successor = PreparedHeadCanonicalMutation::prepare(&session, Some(observed)).unwrap();
        let persisted = successor.clone();
        let successor_outcome = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &persisted))
            .await
            .unwrap();
        assert_eq!(
            successor_outcome,
            HeadCanonicalMutationApplyOutcome::Applied,
            "the changed metadata cell must advance the canonical head"
        );
        let runtime_successor = successor.successor_head().clone();
        store
            .in_write_txn(move |tx| {
                retain_runtime_boundary_head_metadata_in_txn(tx, &runtime_successor)
            })
            .await
            .unwrap();

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            r"
            UPDATE session_head_metadata_cells
            SET metadata_json = X'7B7D'
            WHERE session_id = ?1
              AND metadata_key = 'application'
              AND exact_value_digest <> (
                  SELECT exact_value_digest
                  FROM session_head_metadata_current
                  WHERE session_id = ?1 AND metadata_key = 'application'
              )
            ",
            params![session.id().to_string()],
        )
        .unwrap();
        drop(conn);

        let exact_retry = successor.clone();
        let error = store
            .in_read_txn(move |tx| {
                verify_prepared_head_canonical_rows_for_exact_retry_in_txn(tx, &exact_retry)
            })
            .await
            .expect_err("retry must recompute and reject corrupt retained predecessor bytes");
        assert!(matches!(error, SessionStoreError::Corrupted(id) if id == *session.id()));
    }

    #[tokio::test]
    async fn list_pages_compact_heads_before_metadata_hydration() {
        let (_dir, store) = temp_store();
        let (newer, newer_root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": "newer"}));
        let (older, older_root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": "older"}));
        store
            .in_write_txn(move |tx| {
                assert_eq!(
                    apply_prepared_head_canonical_mutation_in_txn(tx, &newer_root)?,
                    HeadCanonicalMutationApplyOutcome::Applied,
                    "the newer list fixture must be installed"
                );
                assert_eq!(
                    apply_prepared_head_canonical_mutation_in_txn(tx, &older_root)?,
                    HeadCanonicalMutationApplyOutcome::Applied,
                    "the older list fixture must be installed"
                );
                Ok(())
            })
            .await
            .unwrap();

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_heads SET updated_at_ms = 2000 WHERE session_id = ?1",
            params![newer.id().to_string()],
        )
        .unwrap();
        conn.execute(
            "UPDATE session_heads SET updated_at_ms = 1000 WHERE session_id = ?1",
            params![older.id().to_string()],
        )
        .unwrap();
        conn.execute(
            "UPDATE session_head_metadata_cells SET metadata_json = X'7B7D' \
             WHERE session_id = ?1",
            params![older.id().to_string()],
        )
        .unwrap();
        drop(conn);

        let first_page = store
            .list(SessionFilter {
                limit: Some(1),
                ..SessionFilter::default()
            })
            .await
            .expect("unselected corrupt metadata payload must not be hydrated");
        assert_eq!(first_page.len(), 1);
        assert_eq!(first_page[0].id, *newer.id());

        assert!(matches!(
            store
                .list(SessionFilter {
                    limit: Some(1),
                    offset: Some(1),
                    ..SessionFilter::default()
                })
                .await,
            Err(SessionStoreError::Corrupted(id)) if id == *older.id()
        ));
    }

    #[tokio::test]
    async fn prepared_retry_refuses_a_missing_metadata_cell() {
        let (_dir, store) = temp_store();
        let (session, root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": 1}));
        let initial = root.clone();
        let initial_outcome = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &initial))
            .await
            .unwrap();
        assert_eq!(
            initial_outcome,
            HeadCanonicalMutationApplyOutcome::Applied,
            "the fixture root must be installed before its metadata cell is removed"
        );
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "DELETE FROM session_head_metadata_cells WHERE session_id = ?1",
            params![session.id().to_string()],
        )
        .unwrap();
        drop(conn);

        let error = store
            .in_write_txn(move |tx| apply_prepared_head_canonical_mutation_in_txn(tx, &root))
            .await
            .expect_err("exact retry must point-check its immutable metadata cell");
        assert!(matches!(error, SessionStoreError::Corrupted(id) if id == *session.id()));
    }

    /// Seed a head-canonical session through the incremental contract:
    /// root strand rows + a Create head.
    async fn seed_incremental(
        inc: &Arc<dyn IncrementalSessionStore>,
        session: &Session,
    ) -> SessionHead {
        let root = TranscriptStrandId::root();
        inc.append_messages(session.id(), &root, 0, session.messages())
            .await
            .unwrap();
        let head = SessionHead::from_session(session, root, 0).unwrap();
        inc.save_head(&head, SessionHeadCas::Create).await.unwrap();
        head
    }

    fn strand_row_count(path: &Path, id: &SessionId, strand: &TranscriptStrandId) -> i64 {
        let conn = open_connection(path).unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM session_strand_messages WHERE session_id = ?1 AND strand = ?2",
            params![id.to_string(), strand.as_str()],
            |row| row.get(0),
        )
        .unwrap()
    }

    /// Every strand row the session persists, across all strands.
    fn total_strand_rows(path: &Path, id: &SessionId) -> i64 {
        let conn = open_connection(path).unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM session_strand_messages WHERE session_id = ?1",
            params![id.to_string()],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn strand_link_count(path: &Path, id: &SessionId) -> i64 {
        let conn = open_connection(path).unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM session_strand_links WHERE session_id = ?1",
            params![id.to_string()],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn blob_row_bytes(path: &Path, id: &SessionId) -> Option<Vec<u8>> {
        let conn = open_connection(path).unwrap();
        conn.query_row(
            "SELECT session_json FROM sessions WHERE session_id = ?1",
            params![id.to_string()],
            |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
        )
        .optional()
        .unwrap()
    }

    /// Transcript-history retention re-anchors the live Session's graph after
    /// each compaction. HeadCanonical persistence must keep committing the
    /// pending occurrence from the re-anchored graph, and a cold load replays
    /// the store's whole graph with the same rolling identity.
    /// The store's proof that a rewritten physical head descends from a
    /// runtime boundary: the head written over a boundary by a compacting
    /// mutation descends from it, and the run's rows after the rewrite start
    /// at the rewrite's endpoint. A boundary whose rewrite prefix the
    /// persisted rewrite rows do not bridge is unproven, which the caller
    /// holds, not a store error.
    #[tokio::test]
    async fn a_rewritten_head_descends_from_the_head_it_was_written_over() {
        let (dir, store) = temp_store();
        let incremental = incremental(&store);
        let mut session = Session::new();
        for turn in 0..3 {
            session.push(user(&format!("seed {turn}")));
        }
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");
        let boundary = root.successor_head().clone();
        session.push(user("run row"));
        let end = session.messages().len();
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end },
                vec![user("summary")],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("commit rewrite");
        session.push(user("after the rewrite"));
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &session,
            &boundary,
            boundary.clone(),
        )
        .expect("prepare the compacting checkpoint");
        incremental
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("persist the compacting checkpoint");
        let physical = rewrite.successor_head().clone();

        let mut conn = Connection::open(dir.path().join("sessions.sqlite3")).expect("open");
        let tx = conn.transaction().expect("read transaction");
        let descent =
            verify_physical_head_rewrite_descent_for_runtime_in_txn(&tx, &boundary, &physical)
                .expect("the store reads both heads");
        assert_eq!(
            descent.verdict(),
            &RewriteDescentVerdict::Proven {
                live_tail_base: physical.message_count - 1
            }
        );

        let mut unbridged = boundary.clone();
        unbridged.rewrite_prefix = physical.rewrite_prefix.clone();
        let descent =
            verify_physical_head_rewrite_descent_for_runtime_in_txn(&tx, &unbridged, &physical)
                .expect("an unproven descent is a verdict, not a store error");
        assert!(
            matches!(descent.verdict(), RewriteDescentVerdict::Unproven { .. }),
            "{:?}",
            descent.verdict()
        );
    }

    #[tokio::test]
    async fn head_canonical_persistence_survives_in_memory_history_retirement() {
        let (_dir, store) = temp_store();
        let incremental = incremental(&store);
        let mut session = Session::new();
        for turn in 0..4 {
            session.push(user(&format!("seed {turn}")));
        }
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");
        let mut observed_head = root.successor_head().clone();
        let retention = meerkat_core::TranscriptHistoryRetention::from_count(2).expect("retention");
        for cycle in 0..10 {
            for turn in 0..8 {
                session.push(user(&format!("cycle {cycle} turn {turn}")));
            }
            let end = session.messages().len();
            session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 0, end },
                    vec![user(&format!("summary {cycle}"))],
                    TranscriptRewriteReason::new("compaction"),
                    Some("unit-test".to_string()),
                    None,
                )
                .expect("commit rewrite");
            session
                .retire_transcript_history(retention)
                .expect("retire history");
            let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
                &session,
                &observed_head,
                observed_head.clone(),
            )
            .expect("prepare rewrite from a re-anchored graph");
            assert_eq!(
                rewrite.steps().len(),
                1,
                "cycle {cycle} persists one occurrence"
            );
            assert_eq!(
                incremental
                    .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                    .await
                    .expect("persist rewrite"),
                rewrite.successor_head_token()
            );
            rewrite
                .acknowledge_physical_projection(&mut session, rewrite.successor_head_token())
                .expect("acknowledge rewrite");
            observed_head = rewrite.successor_head().clone();
        }
        let live = session
            .transcript_history_state()
            .expect("live graph")
            .expect("live graph present");
        assert_eq!(live.retired_count(), 8);
        let loaded = store
            .load(session.id())
            .await
            .expect("cold load")
            .expect("session present");
        assert_eq!(loaded.messages(), session.messages());
        let replayed = loaded
            .transcript_history_state()
            .expect("replayed graph")
            .expect("replayed graph present");
        assert_eq!(replayed.commit_count(), 10);
        assert_eq!(
            replayed.retired_count(),
            8,
            "the store retires its rows to the live graph's cut in the rewrite transaction"
        );
        assert_eq!(replayed.graph_prefix(), live.graph_prefix());
        assert_eq!(replayed.rewrite_prefix(), live.rewrite_prefix());
    }

    /// Bytes an ordinary HeadCanonical turn hands the store: appended rows,
    /// the changed metadata cells and the compact successor head. The
    /// transcript-history graph is never among them, however large it grows:
    /// it leaves the session only as per-occurrence edges at rewrite commits.
    fn ordinary_turn_carried_bytes(mutation: &PreparedHeadCanonicalMutation) -> usize {
        let rows: usize = mutation.serialized_suffix().iter().map(Vec::len).sum();
        let cells: usize = mutation
            .metadata_projection()
            .mutations()
            .iter()
            .filter_map(|mutation| mutation.successor())
            .map(|cell| cell.canonical_json().len())
            .sum();
        let head = serde_json::to_vec(mutation.successor_head())
            .expect("encode head")
            .len();
        rows + cells + head
    }

    #[tokio::test]
    async fn ordinary_head_canonical_turn_bytes_stay_o_delta_while_history_grows() {
        let (_dir, store) = temp_store();
        let incremental = incremental(&store);
        let mut session = Session::new();
        session.push(user("seed"));
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");
        // Every turn commits its own boundary, so the committed runtime head
        // and the observed physical head advance together.
        let mut observed_head = root.successor_head().clone();
        let filler = "history ".repeat(256);
        let mut per_turn = Vec::new();
        for cycle in 0..24 {
            // Ordinary turns between compactions: each must carry only its
            // own rows, whatever the accumulated (un-retired) graph holds.
            for turn in 0..3 {
                session.push(user(&format!("cycle {cycle} turn {turn} {filler}")));
                let mutation = PreparedHeadCanonicalMutation::prepare_intra_turn(
                    &session,
                    &observed_head,
                    observed_head.clone(),
                )
                .expect("prepare ordinary turn");
                per_turn.push(ordinary_turn_carried_bytes(&mutation));
                incremental
                    .apply_prepared_head_canonical_mutation(&mutation)
                    .await
                    .expect("persist ordinary turn");
                mutation
                    .acknowledge_session(&mut session, mutation.successor_head_token())
                    .expect("acknowledge ordinary turn");
                observed_head = mutation.successor_head().clone();
            }
            let end = session.messages().len();
            session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 0, end },
                    vec![user(&format!("summary {cycle}"))],
                    TranscriptRewriteReason::new("compaction"),
                    Some("unit-test".to_string()),
                    None,
                )
                .expect("commit rewrite");
            let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
                &session,
                &observed_head,
                observed_head.clone(),
            )
            .expect("prepare rewrite");
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await
                .expect("persist rewrite");
            rewrite
                .acknowledge_physical_projection(&mut session, rewrite.successor_head_token())
                .expect("acknowledge rewrite");
            observed_head = rewrite.successor_head().clone();
        }
        let whole_document = session.to_persisted_bytes().expect("encode").len();
        let first = per_turn[0];
        let last = *per_turn.last().expect("turns ran");
        let max = per_turn.iter().copied().max().expect("turns ran");
        eprintln!(
            "ordinary HeadCanonical turn bytes: first {first}, max {max}, last {last}; whole document {whole_document}"
        );
        assert!(
            max <= first + 4096,
            "ordinary-turn bytes must not grow with history: first {first}, max {max}"
        );
        assert!(
            last * 50 < whole_document,
            "an ordinary turn ({last} bytes) must be a sliver of the whole document ({whole_document} bytes) a blob store would write"
        );
    }

    /// Stored rewrite rows, strand rows, and their payload bytes.
    fn head_canonical_row_footprint(path: &Path, id: &SessionId) -> (i64, i64, i64) {
        let conn = Connection::open(path).expect("open store");
        let id = id.to_string();
        let rewrites: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_rewrites WHERE session_id = ?1",
                params![id],
                |row| row.get(0),
            )
            .expect("count rewrites");
        let strand_rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_strand_messages WHERE session_id = ?1",
                params![id],
                |row| row.get(0),
            )
            .expect("count strand rows");
        let bytes: i64 = conn
            .query_row(
                "SELECT
                    (SELECT COALESCE(SUM(LENGTH(graph_edge_json) + LENGTH(commit_json)), 0)
                       FROM session_rewrites WHERE session_id = ?1)
                  + (SELECT COALESCE(SUM(LENGTH(message_json)), 0)
                       FROM session_strand_messages WHERE session_id = ?1)
                  + (SELECT COALESCE(SUM(LENGTH(base_json)), 0)
                       FROM session_transcript_retirements WHERE session_id = ?1)",
                params![id],
                |row| row.get(0),
            )
            .expect("sum bytes");
        (rewrites, strand_rows, bytes)
    }

    /// Retention bounds a head-canonical store, not only blob documents: the
    /// rewrite transaction retires the stored graph to the live cut, deletes
    /// the edge rows below it and collects strands only retired history could
    /// reach. Rows and bytes stay flat however many compactions run, and a
    /// cold load replays the re-anchored graph with the same rolling identity.
    /// Drive `cycles` compaction rewrites through the prepared HeadCanonical
    /// path, each preceded by ordinary turns and followed by a live-tail
    /// message persisted in the same rewrite mutation (a compaction whose
    /// turn continues before the write lands). Returns the session and the
    /// last observed head.
    async fn rewrite_cycles_with_live_tail(
        store: &SqliteSessionStore,
        cycles: usize,
        retention: Option<meerkat_core::TranscriptHistoryRetention>,
    ) -> Session {
        let incremental = incremental(store);
        let mut session = Session::new();
        session.push(user("seed"));
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");
        let mut observed_head = root.successor_head().clone();
        for cycle in 0..cycles {
            for turn in 0..2 {
                session.push(user(&format!("cycle {cycle} turn {turn}")));
                let mutation = PreparedHeadCanonicalMutation::prepare_intra_turn(
                    &session,
                    &observed_head,
                    observed_head.clone(),
                )
                .expect("prepare ordinary turn");
                incremental
                    .apply_prepared_head_canonical_mutation(&mutation)
                    .await
                    .expect("persist ordinary turn");
                mutation
                    .acknowledge_session(&mut session, mutation.successor_head_token())
                    .expect("acknowledge ordinary turn");
                observed_head = mutation.successor_head().clone();
            }
            // Shrink everything but the newest message into one summary.
            let end = session.messages().len() - 1;
            session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 0, end },
                    vec![user(&format!("summary {cycle}"))],
                    TranscriptRewriteReason::new("compaction"),
                    Some("unit-test".to_string()),
                    None,
                )
                .expect("commit rewrite");
            if let Some(retention) = retention {
                session
                    .retire_transcript_history(retention)
                    .expect("retire live history");
            }
            // The live tail: appended after the rewrite commit, persisted by
            // the same rewrite mutation.
            session.push(user(&format!("cycle {cycle} live tail")));
            let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
                &session,
                &observed_head,
                observed_head.clone(),
            )
            .expect("prepare rewrite");
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await
                .map_err(|error| format!("cycle {cycle}: persist rewrite: {error}"))
                .expect("persist rewrite");
            rewrite
                .acknowledge_physical_projection(&mut session, rewrite.successor_head_token())
                .expect("acknowledge rewrite");
            observed_head = rewrite.successor_head().clone();
            let loaded = store
                .load(session.id())
                .await
                .map_err(|error| format!("cycle {cycle}: cold load: {error}"))
                .expect("cold load")
                .expect("session present");
            assert_eq!(loaded.messages(), session.messages(), "cycle {cycle}");
        }
        session
    }

    /// What one verification of `id`'s physical head reads.
    async fn one_verification_reads(
        store: &SqliteSessionStore,
        id: &SessionId,
    ) -> (SessionHead, read_tally::ReadTally) {
        let head = incremental(store)
            .load_head(id)
            .await
            .expect("load head")
            .expect("head");
        let verified = head.clone();
        let tally = store
            .in_read_txn(move |tx| {
                read_tally::take();
                verify_physical_head_canonical_in_txn(tx, &verified)?;
                Ok(read_tally::take())
            })
            .await
            .expect("the head verifies");
        (head, tally)
    }

    /// Drive `cycles` compactions through the prepared HeadCanonical path as
    /// [`rewrite_cycles_with_live_tail`] does, with a transcript that stays
    /// long: each cycle appends `turns` ordinary turns, then one rewrite
    /// replaces the older half of the transcript by one summary and persists
    /// a live-tail message with it.
    async fn compaction_cycles_keeping_half(
        store: &SqliteSessionStore,
        cycles: usize,
        turns: usize,
        retention: Option<meerkat_core::TranscriptHistoryRetention>,
    ) -> Session {
        let incremental = incremental(store);
        let mut session = Session::new();
        session.push(user("seed"));
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");
        let mut observed_head = root.successor_head().clone();
        for cycle in 0..cycles {
            for turn in 0..turns {
                session.push(user(&format!("cycle {cycle} turn {turn}")));
                let mutation = PreparedHeadCanonicalMutation::prepare_intra_turn(
                    &session,
                    &observed_head,
                    observed_head.clone(),
                )
                .expect("prepare ordinary turn");
                incremental
                    .apply_prepared_head_canonical_mutation(&mutation)
                    .await
                    .expect("persist ordinary turn");
                mutation
                    .acknowledge_session(&mut session, mutation.successor_head_token())
                    .expect("acknowledge ordinary turn");
                observed_head = mutation.successor_head().clone();
            }
            let end = session.messages().len() / 2;
            session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 0, end },
                    vec![user(&format!("summary {cycle}"))],
                    TranscriptRewriteReason::new("compaction"),
                    Some("unit-test".to_string()),
                    None,
                )
                .expect("commit rewrite");
            if let Some(retention) = retention {
                session
                    .retire_transcript_history(retention)
                    .expect("retire live history");
            }
            session.push(user(&format!("cycle {cycle} live tail")));
            let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
                &session,
                &observed_head,
                observed_head.clone(),
            )
            .expect("prepare rewrite");
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await
                .map_err(|error| format!("cycle {cycle}: persist rewrite: {error}"))
                .expect("persist rewrite");
            rewrite
                .acknowledge_physical_projection(&mut session, rewrite.successor_head_token())
                .expect("acknowledge rewrite");
            observed_head = rewrite.successor_head().clone();
        }
        session
    }

    // One verification of a head reads each rewrite document the store keeps
    // for the session once, wherever the head's row-lineage anchor stands: on
    // the first anchor of a session that never retired a rewrite, at the
    // retention cut, and right after the anchor was re-minted. The rewrites
    // after the anchor are the ones the lineage replay needs, and the history
    // replay of the same verification has read them already.
    #[tokio::test]
    async fn a_verification_reads_each_rewrite_document_once() {
        let retention = meerkat_core::TranscriptHistoryRetention::from_count(4).expect("retention");
        // Compactions, retention, and how many rewrites the anchor is behind
        // the head afterwards.
        for (cycles, retention, behind) in [
            (0_usize, None, 0_u64),
            (3, None, 3),
            (9, Some(retention), 4),
            (10, Some(retention), 0),
        ] {
            let (_dir, store) = temp_store();
            let session = compaction_cycles_keeping_half(&store, cycles, 6, retention).await;
            let (head, tally) = one_verification_reads(&store, session.id()).await;
            let anchor = head.row_lineage_anchor.as_ref().expect("anchor");
            assert_eq!(
                head.rewrite_count - anchor.rewrite_count(),
                behind,
                "{cycles} compactions: the anchor is {behind} rewrites behind the head"
            );
            let (stored, _strand_rows, _bytes) =
                head_canonical_row_footprint(store.path(), session.id());
            assert_eq!(tally.verifications, 1, "{cycles} compactions");
            assert_eq!(
                tally.rewrite_documents,
                u64::try_from(stored).expect("a row count"),
                "{cycles} compactions, the anchor {behind} rewrites behind: one verification \
                 reads each of the {stored} stored rewrite documents once"
            );
            let loaded = store
                .load(session.id())
                .await
                .expect("cold load")
                .expect("session present");
            assert_eq!(
                loaded.messages(),
                session.messages(),
                "{cycles} compactions"
            );
        }
    }

    /// Append `turns` ordinary turns to a stored session, each persisted by
    /// its own mutation.
    async fn append_ordinary_turns(
        store: &SqliteSessionStore,
        session: &mut Session,
        turns: usize,
    ) {
        let incremental = incremental(store);
        let mut observed_head = incremental
            .load_head(session.id())
            .await
            .expect("load head")
            .expect("head");
        for turn in 0..turns {
            session.push(user(&format!("appended turn {turn}")));
            let mutation = PreparedHeadCanonicalMutation::prepare_intra_turn(
                session,
                &observed_head,
                observed_head.clone(),
            )
            .expect("prepare ordinary turn");
            incremental
                .apply_prepared_head_canonical_mutation(&mutation)
                .await
                .expect("persist ordinary turn");
            mutation
                .acknowledge_session(session, mutation.successor_head_token())
                .expect("acknowledge ordinary turn");
            observed_head = mutation.successor_head().clone();
        }
    }

    // Where no rewrite follows the head's row-lineage anchor, one verification
    // fetches each row of the transcript once: a session that never
    // compacted, and a session whose last compaction re-minted the anchor,
    // each with turns appended since. The head's rows are the anchor's rows
    // and the tail after them, which the replay has read: the tail is not
    // read once for the rewrite history and once for the row lineage, and the
    // head's strand is not resolved a second time. Where rewrites follow the
    // anchor, the lineage replay still reads their parent rows and resolves
    // the head's strand besides.
    #[tokio::test]
    async fn a_verification_fetches_each_transcript_row_once_where_no_rewrite_follows_the_anchor() {
        let (_dir, store) = temp_store();
        let mut session = compaction_cycles_keeping_half(&store, 0, 0, None).await;
        append_ordinary_turns(&store, &mut session, 24).await;
        let (head, tally) = one_verification_reads(&store, session.id()).await;
        assert_eq!(head.rewrite_count, 0, "the session never compacted");
        assert_eq!(head.message_count, 25);
        assert_eq!(
            tally.strand_rows, head.message_count,
            "a session that never compacted: each of its rows is fetched once"
        );
        let loaded = store
            .load(session.id())
            .await
            .expect("cold load")
            .expect("session present");
        assert_eq!(loaded.messages(), session.messages());

        let (_dir, store) = temp_store();
        let retention = meerkat_core::TranscriptHistoryRetention::from_count(4).expect("retention");
        let mut session = compaction_cycles_keeping_half(&store, 5, 8, Some(retention)).await;
        append_ordinary_turns(&store, &mut session, 24).await;
        let (head, tally) = one_verification_reads(&store, session.id()).await;
        let anchor = head.row_lineage_anchor.as_ref().expect("anchor");
        assert_eq!(
            anchor.rewrite_count(),
            head.rewrite_count,
            "the last compaction re-minted the anchor"
        );
        assert!(
            anchor.message_count() + 24 <= head.message_count,
            "the appended turns follow the anchor"
        );
        assert_eq!(
            tally.strand_rows, head.message_count,
            "no rewrite after the anchor: each row of the transcript is fetched once"
        );
        let loaded = store
            .load(session.id())
            .await
            .expect("cold load")
            .expect("session present");
        assert_eq!(loaded.messages(), session.messages());
    }

    #[tokio::test]
    async fn borrowed_saves_extend_linked_and_rotated_rewrites_without_rebasing() {
        for (cycles, turns, keep) in [(3, 6, None), (5, 8, Some(4))] {
            let (_dir, store) = temp_store();
            let retention =
                keep.map(|n| meerkat_core::TranscriptHistoryRetention::from_count(n).unwrap());
            let mut session =
                compaction_cycles_keeping_half(&store, cycles, turns, retention).await;
            let inc = incremental(&store);
            let id = session.id().clone();
            let before = inc.load_head(&id).await.unwrap().unwrap();
            let initial_rows = total_strand_rows(store.path(), &id);
            let anchor = before.row_lineage_anchor.as_ref().unwrap();
            assert_eq!(
                anchor.rewrite_count() == before.rewrite_count,
                keep.is_some()
            );
            let mut stale = session.clone();
            stale.push(user("divergent"));
            for index in 0..3 {
                session.set_metadata("round", serde_json::json!(index));
                session.push(user(&format!("tail {index}")));
                store.save(&session).await.expect("save borrowed session");
                let head = inc.load_head(&id).await.unwrap().unwrap();
                assert_eq!(head.strand, before.strand);
                assert_eq!(head.rewrite_prefix, before.rewrite_prefix);
                assert_eq!(head.graph_prefix, before.graph_prefix);
                assert_eq!(head.row_lineage_anchor, before.row_lineage_anchor);
                assert_eq!(head.realtime_event_prefix, before.realtime_event_prefix);
                assert_eq!(head.message_count, before.message_count + index + 1);
                let token = session_head_cas_token(&head).unwrap();
                store.save(&session).await.expect("retry");
                assert!(store.save(&stale).await.is_err());
                let after = inc.load_head(&id).await.unwrap().unwrap();
                assert_eq!(session_head_cas_token(&after).unwrap(), token);
                let reopened = SqliteSessionStore::open(store.path()).unwrap();
                let restored = reopened.load(&id).await.unwrap().unwrap();
                assert_eq!(restored.messages(), session.messages());
                assert_eq!(
                    restored.metadata().get("round"),
                    session.metadata().get("round")
                );
            }
            session.remove_metadata("round");
            store.save(&session).await.expect("metadata-only save");
            let restored = store.load(&id).await.unwrap().unwrap();
            assert!(!restored.metadata().contains_key("round"));
            assert_eq!(restored.messages(), session.messages());
            assert_eq!(total_strand_rows(store.path(), &id), initial_rows + 3);
        }
    }

    #[tokio::test]
    async fn a_verification_fetches_each_append_after_a_linked_rewrite_once() {
        let (_dir, store) = temp_store();
        let mut session = compaction_cycles_keeping_half(&store, 3, 6, None).await;
        let (before, baseline) = one_verification_reads(&store, session.id()).await;
        let anchor = before.row_lineage_anchor.as_ref().expect("anchor");
        assert!(anchor.rewrite_count() < before.rewrite_count);

        append_ordinary_turns(&store, &mut session, 24).await;
        let (after, reads) = one_verification_reads(&store, session.id()).await;
        assert_eq!(after.strand, before.strand);
        assert_eq!(after.message_count, before.message_count + 24);
        assert_eq!(reads.strand_rows, baseline.strand_rows + 24);
        assert_eq!(reads.verified_tail_rows, baseline.verified_tail_rows + 24);
        let loaded = store
            .load(session.id())
            .await
            .expect("cold load")
            .expect("session present");
        assert_eq!(loaded.messages(), session.messages());
    }

    #[tokio::test]
    async fn verified_tail_requires_the_exact_rotated_anchor_prefix() {
        let (_dir, store) = temp_store();
        let retention = meerkat_core::TranscriptHistoryRetention::from_count(4).expect("retention");
        let session = compaction_cycles_keeping_half(&store, 5, 8, Some(retention)).await;
        let (head, tally) = one_verification_reads(&store, session.id()).await;
        let anchor = head.row_lineage_anchor.as_ref().expect("anchor");
        assert_eq!(anchor.rewrite_count(), head.rewrite_count);
        assert!(anchor.message_count() < head.message_count);
        assert_eq!(
            tally.verified_tail_rows,
            head.message_count - anchor.message_count()
        );

        // Preserve the anchor's flat commitment and row count, changing only
        // its operation lineage. The graph still verifies the physical tail.
        let mut forged = head.clone();
        let mut wire = serde_json::to_value(anchor).expect("anchor json");
        assert_ne!(anchor.prefix(), anchor.materialized_prefix());
        wire["prefix"] = wire["materialized_prefix"].clone();
        forged.row_lineage_anchor = Some(serde_json::from_value(wire).expect("forged anchor"));
        store
            .in_read_txn(move |tx| {
                let graph = replay_head_canonical_history_with_rows_in_txn(tx, &head)?
                    .expect("replayed graph");
                for (candidate, valid) in [(&head, true), (&forged, false)] {
                    let mut independent = candidate.begin_row_lineage_replay()?;
                    independent.append_serialized_rows(&candidate.strand, &graph.live_tail.rows)?;
                    let independent = independent.finish(candidate);
                    let shared = candidate
                        .begin_row_lineage_replay()?
                        .finish_with_verified_live_tail(candidate, &graph.history);
                    if valid {
                        independent?;
                        shared?;
                    } else {
                        for result in [independent, shared] {
                            assert!(matches!(
                                result,
                                Err(SessionStoreError::Corrupted(id)) if id == head.id
                            ));
                        }
                    }
                }
                Ok(())
            })
            .await
            .expect("both replay paths agree");
    }

    #[tokio::test]
    async fn verified_tail_still_checks_physical_bytes_after_a_rewrite() {
        let (_dir, store) = temp_store();
        let session = compaction_cycles_keeping_half(&store, 1, 4, None).await;
        let (head, tally) = one_verification_reads(&store, session.id()).await;
        assert_eq!(tally.verified_tail_rows, 1);
        // Equivalent JSON with different bytes must fail before hydration.
        let connection = open_connection(store.path()).expect("open store");
        let updated = connection
            .execute(
                "UPDATE session_strand_messages
                 SET message_json = CAST(message_json || ' ' AS BLOB)
                 WHERE session_id = ?1 AND strand = ?2 AND seq = ?3",
                params![
                    head.id.to_string(),
                    head.strand.as_str(),
                    head.message_count - 1
                ],
            )
            .expect("change the physical tail");
        assert_eq!(updated, 1);
        drop(connection);
        assert!(matches!(
            store.load(session.id()).await,
            Err(SessionStoreError::Serialization(_))
        ));
    }

    // A head whose own strand has an overlay link is resolved through that
    // link, also where no rewrite follows its anchor. No writer leaves a link
    // there (a rotation settles the strand it anchors on), so this store is
    // made by hand: a link that serves the head strand's rows from another
    // strand, which holds the anchor's row and then rows that are not the
    // head's. The head's own rows are all in place, and it is read as a
    // runtime boundary, which is not held to the physical row shape. It is
    // refused: what the link resolves is not the head's transcript.
    #[tokio::test]
    async fn a_head_whose_strand_has_an_overlay_link_is_resolved_through_it() {
        let (_dir, store) = temp_store();
        let mut session = compaction_cycles_keeping_half(&store, 0, 0, None).await;
        append_ordinary_turns(&store, &mut session, 3).await;
        let head = incremental(&store)
            .load_head(session.id())
            .await
            .expect("load head")
            .expect("head");
        let anchor = head.row_lineage_anchor.as_ref().expect("anchor");
        assert_eq!(head.rewrite_count, 0, "no rewrite follows the anchor");
        assert_eq!(
            (anchor.message_count(), head.message_count),
            (1, 4),
            "three rows follow the anchor"
        );
        let retained = head.clone();
        store
            .in_write_txn(move |tx| retain_runtime_boundary_head_metadata_in_txn(tx, &retained))
            .await
            .expect("retain the head as the runtime boundary");
        let boundary = head.clone();
        let verified = store
            .in_read_txn(move |tx| verify_runtime_boundary_head_canonical_in_txn(tx, &boundary))
            .await
            .expect("the boundary verifies while its strand has no link");
        assert_eq!(verified.session().messages(), session.messages());

        let connection = open_connection(store.path()).expect("open store");
        let other_strand = "a-strand-of-other-rows";
        let anchor_row: Vec<u8> = connection
            .query_row(
                "SELECT message_json FROM session_strand_messages
                 WHERE session_id = ?1 AND strand = ?2 AND seq = 0",
                params![session.id().to_string(), head.strand.as_str()],
                |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
            )
            .expect("the anchor's row");
        let mut other_rows = vec![anchor_row];
        for seq in 1..4 {
            other_rows.push(
                serde_json::to_vec(&user(&format!("another strand's row {seq}")))
                    .expect("serialize a row"),
            );
        }
        for (seq, row) in other_rows.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO session_strand_messages
                         (session_id, strand, seq, message_json, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 0)",
                    params![
                        session.id().to_string(),
                        other_strand,
                        i64::try_from(seq).expect("a row index"),
                        row,
                    ],
                )
                .expect("insert the other strand's row");
        }
        // By this link the other strand serves all four rows of the head's
        // strand, which by the link's account owns none; its own four rows
        // stay where they are.
        connection
            .execute(
                "INSERT INTO session_strand_links
                     (session_id, strand, successor, strand_len, splice_start, splice_end,
                      successor_end, created_at_ms)
                 VALUES (?1, ?2, ?3, 4, 1, 1, 1, 0)",
                params![session.id().to_string(), head.strand.as_str(), other_strand],
            )
            .expect("insert the overlay link");
        drop(connection);

        let boundary = head.clone();
        let error = store
            .in_read_txn(move |tx| {
                verify_runtime_boundary_head_canonical_in_txn(tx, &boundary)
                    .map(|verified| verified.session().messages().len())
            })
            .await
            .expect_err("rows resolved through the link are not the head's transcript");
        assert!(
            matches!(error, SessionStoreError::Corrupted(ref id) if id == session.id()),
            "unexpected refusal: {error:?}"
        );
    }

    // The lineage replay takes the history replay's tail only where both
    // stand at the same count. A rotated anchor written before 0.8.51 also
    // sealed the live tail after its edge's result. With no rewrite after
    // it, the history replay's tail starts at the edge's result and the
    // lineage replay stands one row later, at the anchor's end, so the
    // lineage replay reads its own tail. First right after the rotation,
    // where the released anchor is the head's current anchor, then with
    // turns appended: each appended row is fetched once by each pass, and
    // the head's strand, which has no link, is not resolved a second time.
    #[tokio::test]
    async fn an_anchor_that_seals_rows_past_its_edge_result_keeps_its_own_tail_read() {
        let (_dir, store) = temp_store();
        let interval = usize::try_from(SESSION_ROW_LINEAGE_REBASE_INTERVAL).expect("interval");
        // The rotation lands on rewrite `interval`, and no rewrite follows.
        let session = rewrite_cycles_with_live_tail(&store, interval, None).await;
        let head = incremental(&store)
            .load_head(session.id())
            .await
            .expect("load head")
            .expect("head");
        let anchor = head.row_lineage_anchor.clone().expect("anchor");
        assert_eq!(
            anchor.rewrite_count(),
            head.rewrite_count,
            "no rewrite follows the anchor"
        );
        assert_eq!(
            anchor.message_count() + 1,
            head.message_count,
            "the rotating mutation persisted one live-tail row"
        );
        // Rebuild the released shape: the anchor sealed that live-tail row
        // too.
        let released_count = anchor.message_count() + 1;
        let anchor_strand = anchor.strand().clone();
        let replay_head = head.clone();
        let anchor_rows = store
            .in_read_txn(move |tx| {
                let roots = [anchor_strand.clone(), replay_head.strand.clone()];
                let links =
                    bounded_strand_links_for_roots_in_txn(tx, &replay_head.id, &roots, usize::MAX)?;
                resolve_strand_bytes_in_txn(
                    tx,
                    &replay_head.id,
                    &anchor_strand,
                    0..released_count,
                    &links,
                )
            })
            .await
            .expect("anchor strand rows");
        let tail_row = anchor_rows.last().expect("tail row").clone();
        let mut head_json = serde_json::to_value(&head).expect("head json");
        let released_anchor = head_json
            .get_mut("row_lineage_anchor")
            .and_then(serde_json::Value::as_object_mut)
            .expect("anchor object");
        released_anchor.insert(
            "message_count".to_string(),
            serde_json::json!(released_count),
        );
        released_anchor.insert(
            "materialized_prefix".to_string(),
            serde_json::to_value(
                SessionMessageRowPrefixAccumulator::from_serialized_rows(&anchor_rows)
                    .expect("flat prefix"),
            )
            .expect("flat prefix json"),
        );
        released_anchor.insert(
            "prefix".to_string(),
            serde_json::to_value(
                anchor
                    .prefix()
                    .extend_serialized_rows(std::slice::from_ref(&tail_row))
                    .expect("lineage prefix"),
            )
            .expect("lineage prefix json"),
        );
        let released_head: SessionHead =
            serde_json::from_value(head_json).expect("decode released head");
        let released_bytes = serde_json::to_vec(&released_head).expect("released head bytes");
        let released_token = session_head_cas_token(&released_head).expect("released head token");
        let connection = open_connection(store.path()).expect("open store");
        connection
            .execute(
                "UPDATE session_heads SET head_json = ?1, cas_token = ?2 WHERE session_id = ?3",
                params![released_bytes, released_token, session.id().to_string()],
            )
            .expect("write the released head");
        drop(connection);

        // Right after the rotation the released anchor is the head's current
        // anchor, and no row follows it.
        let (at_rotation, at_rotation_reads) = one_verification_reads(&store, session.id()).await;
        let sealed = at_rotation.row_lineage_anchor.as_ref().expect("anchor");
        assert_eq!(sealed.message_count(), released_count);
        assert_eq!(sealed.message_count(), at_rotation.message_count);
        let loaded = store
            .load(session.id())
            .await
            .expect("cold load at the rotation")
            .expect("session present");
        assert_eq!(loaded.messages(), session.messages());

        // With turns appended the released anchor ends before the head, one
        // row past its edge's result.
        let mut session = loaded;
        append_ordinary_turns(&store, &mut session, 3).await;
        let (appended, appended_reads) = one_verification_reads(&store, session.id()).await;
        let sealed = appended.row_lineage_anchor.as_ref().expect("anchor");
        assert_eq!(sealed.rewrite_count(), appended.rewrite_count);
        assert_eq!(sealed.message_count(), released_count);
        assert_eq!(sealed.message_count() + 3, appended.message_count);
        assert_eq!(appended_reads.verified_tail_rows, 0);
        assert_eq!(
            appended_reads.strand_rows,
            at_rotation_reads.strand_rows + 2 * 3,
            "each appended row is fetched once by the history replay and once by the lineage \
             replay's own read, and no row a third time"
        );
        let reloaded = store
            .load(session.id())
            .await
            .expect("cold load after the appended turns")
            .expect("session present");
        assert_eq!(reloaded.messages(), session.messages());
    }

    // A resume with a run in flight verifies the runtime boundary and then
    // the physical head that runs ahead of it. The second step takes the
    // first one's result, so the boundary is verified once and the physical
    // head once. The result is the one the step answers when it verifies the
    // boundary itself, and a verification of another head is refused in the
    // boundary's place.
    #[tokio::test]
    async fn a_physical_head_ahead_of_a_verified_boundary_does_not_verify_the_boundary_again() {
        let (_dir, store) = temp_store();
        let (mut session, root) =
            prepared_root_with_metadata("application", serde_json::json!({"value": 1}));
        let persisted_root = root.clone();
        let _ = store
            .in_write_txn(move |tx| {
                apply_prepared_head_canonical_mutation_in_txn(tx, &persisted_root)
            })
            .await
            .expect("persist root");
        let boundary_head = root.successor_head().clone();
        let retained_boundary = boundary_head.clone();
        store
            .in_write_txn(move |tx| {
                retain_runtime_boundary_head_metadata_in_txn(tx, &retained_boundary)
            })
            .await
            .expect("retain runtime boundary metadata");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");
        for turn in 0..3 {
            session.push(user(&format!("a row of the run in flight {turn}")));
            let observed = incremental(&store)
                .load_head(session.id())
                .await
                .expect("load head")
                .expect("head");
            let append = PreparedHeadCanonicalMutation::prepare(&session, Some(observed))
                .expect("prepare append");
            incremental(&store)
                .apply_prepared_head_canonical_mutation(&append)
                .await
                .expect("persist append");
            append
                .acknowledge_session(&mut session, append.successor_head_token())
                .expect("acknowledge append");
        }
        let physical_head = incremental(&store)
            .load_head(session.id())
            .await
            .expect("load head")
            .expect("head");
        assert!(
            physical_head.message_count > boundary_head.message_count,
            "the physical head runs ahead of the boundary"
        );
        let boundary_count = boundary_head.message_count;

        let (with_result, alone, with_messages, alone_messages, prefixes, refused) = store
            .in_read_txn(move |tx| {
                read_tally::take();
                let boundary = verify_runtime_boundary_head_canonical_in_txn(tx, &boundary_head)?;
                let physical =
                    verify_physical_head_retains_verified_boundary_prefix_for_runtime_in_txn(
                        tx,
                        &boundary_head,
                        &boundary,
                        &physical_head,
                    )?;
                let with_result = read_tally::take();
                let by_itself = verify_physical_head_retains_boundary_prefix_for_runtime_in_txn(
                    tx,
                    &boundary_head,
                    &physical_head,
                )?;
                let alone = read_tally::take();
                let refused =
                    verify_physical_head_retains_verified_boundary_prefix_for_runtime_in_txn(
                        tx,
                        &boundary_head,
                        &physical,
                        &physical_head,
                    )
                    .map(|_| ());
                Ok((
                    with_result,
                    alone,
                    physical.session().messages().to_vec(),
                    by_itself.session().messages().to_vec(),
                    (
                        physical.exact_row_prefix_at(boundary_count),
                        by_itself.exact_row_prefix_at(boundary_count),
                    ),
                    refused,
                ))
            })
            .await
            .expect("both heads verify");
        assert_eq!(
            with_result.verifications, 2,
            "the boundary once and the physical head once"
        );
        assert_eq!(
            alone.verifications, 2,
            "by itself the step verifies the boundary and the physical head"
        );
        assert_eq!(with_messages, session.messages());
        assert_eq!(with_messages, alone_messages);
        assert!(
            prefixes.0.is_some() && prefixes.0 == prefixes.1,
            "both carry the boundary's verified row prefix"
        );
        assert!(
            refused.is_err(),
            "a verification of the physical head is refused in the boundary's place"
        );
    }

    /// A retention cut past the row-lineage anchor rotates the anchor inside
    /// a rewrite mutation. The rotated anchor must seal the transcript the
    /// graph's next edge is based on (the last edge's result), not the live
    /// tail persisted after it, or cold row replay of the next rewrite reads
    /// a base below the anchor and the load reports `Corrupted`.
    #[tokio::test]
    async fn retention_rotated_row_lineage_anchor_excludes_the_live_tail() {
        let (_dir, store) = temp_store();
        let retention = meerkat_core::TranscriptHistoryRetention::from_count(2).expect("retention");
        let session = rewrite_cycles_with_live_tail(&store, 8, Some(retention)).await;
        let head = incremental(&store)
            .load_head(session.id())
            .await
            .expect("load head")
            .expect("head");
        let anchor = head.row_lineage_anchor.as_ref().expect("anchor");
        assert!(
            anchor.rewrite_count() > 0,
            "the retention cut must have rotated the anchor"
        );
    }

    /// A head written before 0.8.51 can carry a rotated anchor that also
    /// sealed the live tail after its edge's result, with a later rewrite row
    /// based below the anchor's end. Cold load replays it from the sealed
    /// edge's result, and the next rewrite re-mints the anchor.
    #[tokio::test]
    async fn released_rotated_anchor_over_the_live_tail_loads_and_self_heals() {
        let (_dir, store) = temp_store();
        let interval = usize::try_from(SESSION_ROW_LINEAGE_REBASE_INTERVAL).expect("interval");
        // Rotation lands on rewrite `interval`; one more rewrite then writes
        // a post-anchor row.
        let session = rewrite_cycles_with_live_tail(&store, interval + 1, None).await;
        let incremental = incremental(&store);
        let head = incremental
            .load_head(session.id())
            .await
            .expect("load head")
            .expect("head");
        let anchor = head.row_lineage_anchor.clone().expect("anchor");
        assert_eq!(anchor.rewrite_count(), SESSION_ROW_LINEAGE_REBASE_INTERVAL);
        // Rebuild the released shape: the anchor sealed the rotating
        // mutation's one live-tail row too.
        let released_count = anchor.message_count() + 1;
        let anchor_strand = anchor.strand().clone();
        let replay_head = head.clone();
        let anchor_rows = store
            .in_read_txn(move |tx| {
                let roots = [anchor_strand.clone(), replay_head.strand.clone()];
                let links =
                    bounded_strand_links_for_roots_in_txn(tx, &replay_head.id, &roots, usize::MAX)?;
                resolve_strand_bytes_in_txn(
                    tx,
                    &replay_head.id,
                    &anchor_strand,
                    0..released_count,
                    &links,
                )
            })
            .await
            .expect("anchor strand rows");
        let tail_row = anchor_rows.last().expect("tail row").clone();
        let mut head_json = serde_json::to_value(&head).expect("head json");
        let released_anchor = head_json
            .get_mut("row_lineage_anchor")
            .and_then(serde_json::Value::as_object_mut)
            .expect("anchor object");
        released_anchor.insert(
            "message_count".to_string(),
            serde_json::json!(released_count),
        );
        released_anchor.insert(
            "materialized_prefix".to_string(),
            serde_json::to_value(
                SessionMessageRowPrefixAccumulator::from_serialized_rows(&anchor_rows)
                    .expect("flat prefix"),
            )
            .expect("flat prefix json"),
        );
        released_anchor.insert(
            "prefix".to_string(),
            serde_json::to_value(
                anchor
                    .prefix()
                    .extend_serialized_rows(std::slice::from_ref(&tail_row))
                    .expect("lineage prefix"),
            )
            .expect("lineage prefix json"),
        );
        let released_head: SessionHead =
            serde_json::from_value(head_json).expect("decode released head");
        let released_bytes = serde_json::to_vec(&released_head).expect("released head bytes");
        let released_token = session_head_cas_token(&released_head).expect("released head token");
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_heads SET head_json = ?1, cas_token = ?2 WHERE session_id = ?3",
            params![released_bytes, released_token, session.id().to_string()],
        )
        .unwrap();
        drop(conn);

        let loaded = store
            .load(session.id())
            .await
            .expect("released anchor cold load")
            .expect("session present");
        assert_eq!(loaded.messages(), session.messages());

        // The next rewrite never preserves the released anchor.
        let mut session = loaded;
        session.push(user("after repair"));
        let observed = incremental
            .load_head(session.id())
            .await
            .expect("load head")
            .expect("head");
        let end = session.messages().len();
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end },
                vec![user("summary after repair")],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("commit rewrite");
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &session,
            &observed,
            observed.clone(),
        )
        .expect("prepare rewrite after repair");
        incremental
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("persist rewrite after repair");
        let healed = rewrite
            .successor_head()
            .row_lineage_anchor
            .clone()
            .expect("anchor");
        assert_eq!(
            healed.rewrite_count(),
            rewrite.successor_head().rewrite_count
        );
        let reloaded = store
            .load(session.id())
            .await
            .expect("cold load after self-heal")
            .expect("session present");
        assert_eq!(reloaded.messages(), session.messages());
    }

    /// The v0.8.50-written rotated-anchor fixture, embedded so archived and
    /// sandboxed test runs need no source-tree path.
    const V0_8_50_ROTATED_ANCHOR_DB: &[u8] =
        include_bytes!("../tests/fixtures/v0_8_50_rotated_anchor_live_tail/sessions.sqlite3");
    const V0_8_50_ROTATED_ANCHOR_EXPECTED: &str =
        include_str!("../tests/fixtures/v0_8_50_rotated_anchor_live_tail/expected.json");

    /// Bytes written by v0.8.50 (see the fixture README): the released
    /// rotated anchor sealed the live tail, so v0.8.50 cannot cold-load this
    /// session. The fixed store migrates the file and loads it through the
    /// released-anchor repair, without writing during the read.
    #[tokio::test]
    async fn v0_8_50_rotated_anchor_fixture_loads_through_the_repair() {
        let expected: serde_json::Value =
            serde_json::from_str(V0_8_50_ROTATED_ANCHOR_EXPECTED).expect("decode expected");
        let session_id =
            SessionId::parse(expected["session_id"].as_str().expect("fixture session id"))
                .expect("parse fixture session id");
        let expected_messages: Vec<Message> =
            serde_json::from_value(expected["messages"].clone()).expect("expected messages");
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        std::fs::write(&path, V0_8_50_ROTATED_ANCHOR_DB).expect("write fixture");
        let store = SqliteSessionStore::open(&path).expect("open and migrate v0.8.50 file");
        let head_before = incremental(&store)
            .load_head(&session_id)
            .await
            .expect("load head")
            .expect("head");
        let anchor = head_before.row_lineage_anchor.clone().expect("anchor");
        assert_eq!(anchor.rewrite_count(), SESSION_ROW_LINEAGE_REBASE_INTERVAL);
        let loaded = store
            .load(&session_id)
            .await
            .expect("v0.8.50 rotated anchor cold load")
            .expect("session present");
        assert_eq!(loaded.messages(), expected_messages.as_slice());
        // A pure read never rewrites the stored head.
        let head_after = incremental(&store)
            .load_head(&session_id)
            .await
            .expect("load head")
            .expect("head");
        assert_eq!(head_after, head_before);

        // Self-heal under retention: the first rewrite after the repaired
        // load re-mints the anchor in the same transaction whose retention
        // cut may retire the edge row the repair replayed from.
        let mut session = loaded;
        session.push(user("after v0.8.50 repair"));
        let end = session.messages().len();
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end },
                vec![user("summary after v0.8.50 repair")],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("commit rewrite");
        session
            .retire_transcript_history(
                meerkat_core::TranscriptHistoryRetention::from_count(2).expect("retention"),
            )
            .expect("retire live history");
        session.push(user("live tail after v0.8.50 repair"));
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &session,
            &head_after,
            head_after.clone(),
        )
        .expect("prepare rewrite after repair");
        incremental(&store)
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("persist rewrite after repair");
        let healed = rewrite
            .successor_head()
            .row_lineage_anchor
            .clone()
            .expect("anchor");
        assert_eq!(
            healed.rewrite_count(),
            rewrite.successor_head().rewrite_count
        );
        assert!(
            rewrite.transcript_retired_count() >= SESSION_ROW_LINEAGE_REBASE_INTERVAL,
            "the cut must reach the edge row the repair replayed from"
        );
        let (kept_rewrite_rows, _, _) = head_canonical_row_footprint(store.path(), &session_id);
        assert_eq!(
            kept_rewrite_rows, 2,
            "the cut retired every row below the re-minted anchor, including the repair's"
        );
        let reloaded = store
            .load(&session_id)
            .await
            .expect("cold load after self-heal under retention")
            .expect("session present");
        assert_eq!(reloaded.messages(), session.messages());
    }

    /// The released-anchor repair is fail-closed: an anchor whose tail rows
    /// do not reproduce its lineage accumulator from the sealed edge's result
    /// stays `Corrupted`.
    #[tokio::test]
    async fn tampered_released_rotated_anchor_stays_corrupted() {
        let expected: serde_json::Value =
            serde_json::from_str(V0_8_50_ROTATED_ANCHOR_EXPECTED).expect("decode expected");
        let session_id =
            SessionId::parse(expected["session_id"].as_str().expect("fixture session id"))
                .expect("parse fixture session id");
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sessions.sqlite3");
        std::fs::write(&path, V0_8_50_ROTATED_ANCHOR_DB).expect("write fixture");
        let store = SqliteSessionStore::open(&path).expect("open and migrate v0.8.50 file");
        let head = incremental(&store)
            .load_head(&session_id)
            .await
            .expect("load head")
            .expect("head");
        let anchor = head.row_lineage_anchor.clone().expect("anchor");
        // Same row count, different lineage: the anchor's last row replaced.
        let forged_tail = serde_json::to_vec(&user("forged tail")).expect("forged row");
        let anchor_rows_but_last = usize::try_from(anchor.message_count() - 1).expect("count");
        let replay_head = head.clone();
        let anchor_strand = anchor.strand().clone();
        let leading_rows = store
            .in_read_txn(move |tx| {
                let roots = [anchor_strand.clone(), replay_head.strand.clone()];
                let links =
                    bounded_strand_links_for_roots_in_txn(tx, &replay_head.id, &roots, usize::MAX)?;
                resolve_strand_bytes_in_txn(
                    tx,
                    &replay_head.id,
                    &anchor_strand,
                    0..u64::try_from(anchor_rows_but_last).expect("count"),
                    &links,
                )
            })
            .await
            .expect("anchor rows");
        let mut forged_prefix = SessionMessageRowPrefixAccumulator::empty()
            .extend_serialized_rows(&leading_rows)
            .expect("forged prefix");
        forged_prefix = forged_prefix
            .extend_serialized_rows(std::slice::from_ref(&forged_tail))
            .expect("forged prefix");
        let mut head_json = serde_json::to_value(&head).expect("head json");
        head_json["row_lineage_anchor"]["prefix"] =
            serde_json::to_value(&forged_prefix).expect("forged prefix json");
        let forged_head: SessionHead =
            serde_json::from_value(head_json).expect("decode forged head");
        let forged_bytes = serde_json::to_vec(&forged_head).expect("forged head bytes");
        let forged_token = session_head_cas_token(&forged_head).expect("forged head token");
        let conn = open_connection(&path).unwrap();
        conn.execute(
            "UPDATE session_heads SET head_json = ?1, cas_token = ?2 WHERE session_id = ?3",
            params![forged_bytes, forged_token, session_id.to_string()],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            store.load(&session_id).await,
            Err(SessionStoreError::Corrupted(corrupted)) if corrupted == session_id
        ));
    }

    /// The pre-retention rotation every `SESSION_ROW_LINEAGE_REBASE_INTERVAL`
    /// rewrites takes the same path: with a live tail in the rotating
    /// mutation, the next rewrite must still cold-load.
    #[tokio::test]
    async fn interval_rotated_row_lineage_anchor_excludes_the_live_tail() {
        let (_dir, store) = temp_store();
        let cycles = usize::try_from(SESSION_ROW_LINEAGE_REBASE_INTERVAL).expect("interval") + 3;
        let session = rewrite_cycles_with_live_tail(&store, cycles, None).await;
        let head = incremental(&store)
            .load_head(session.id())
            .await
            .expect("load head")
            .expect("head");
        assert_eq!(
            head.row_lineage_anchor
                .as_ref()
                .expect("anchor")
                .rewrite_count(),
            SESSION_ROW_LINEAGE_REBASE_INTERVAL
        );
    }

    #[tokio::test]
    async fn head_canonical_rows_stay_bounded_under_history_retention() {
        let (_dir, store) = temp_store();
        let incremental = incremental(&store);
        let mut session = Session::new();
        session.push(user("seed"));
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");
        let mut observed_head = root.successor_head().clone();
        let retention = meerkat_core::TranscriptHistoryRetention::from_count(3).expect("retention");
        let filler = "history ".repeat(128);
        let mut footprints = Vec::new();
        let mut last_rewrite = None;
        for cycle in 0..40 {
            for turn in 0..3 {
                session.push(user(&format!("cycle {cycle} turn {turn} {filler}")));
                let mutation = PreparedHeadCanonicalMutation::prepare_intra_turn(
                    &session,
                    &observed_head,
                    observed_head.clone(),
                )
                .expect("prepare ordinary turn");
                incremental
                    .apply_prepared_head_canonical_mutation(&mutation)
                    .await
                    .expect("persist ordinary turn");
                mutation
                    .acknowledge_session(&mut session, mutation.successor_head_token())
                    .expect("acknowledge ordinary turn");
                observed_head = mutation.successor_head().clone();
            }
            let end = session.messages().len();
            session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 0, end },
                    vec![user(&format!("summary {cycle}"))],
                    TranscriptRewriteReason::new("compaction"),
                    Some("unit-test".to_string()),
                    None,
                )
                .expect("commit rewrite");
            session
                .retire_transcript_history(retention)
                .expect("retire live history");
            let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
                &session,
                &observed_head,
                observed_head.clone(),
            )
            .expect("prepare rewrite");
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await
                .expect("persist rewrite");
            rewrite
                .acknowledge_physical_projection(&mut session, rewrite.successor_head_token())
                .expect("acknowledge rewrite");
            observed_head = rewrite.successor_head().clone();
            footprints.push(head_canonical_row_footprint(store.path(), session.id()));
            last_rewrite = Some(rewrite);
        }
        let (steady_rewrites, steady_strand_rows, steady_bytes) = footprints[9];
        for (cycle, (rewrites, strand_rows, bytes)) in footprints.iter().enumerate().skip(10) {
            assert!(
                *rewrites <= steady_rewrites,
                "cycle {cycle}: {rewrites} rewrite rows (steady {steady_rewrites})"
            );
            assert!(
                *strand_rows <= steady_strand_rows + 2,
                "cycle {cycle}: {strand_rows} strand rows (steady {steady_strand_rows})"
            );
            assert!(
                *bytes <= steady_bytes + 64 * 1024,
                "cycle {cycle}: {bytes} stored bytes (steady {steady_bytes})"
            );
        }
        eprintln!(
            "head-canonical footprint at cycles 10/20/40 (rewrite rows, strand rows, bytes): {:?} {:?} {:?}",
            footprints[9], footprints[19], footprints[39]
        );

        // An exact retry of the last rewrite stays idempotent after pruning.
        let last_rewrite = last_rewrite.expect("rewrites ran");
        assert_eq!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&last_rewrite)
                .await
                .expect("exact retry after retirement"),
            last_rewrite.successor_head_token()
        );

        let live = session
            .transcript_history_state()
            .expect("live graph")
            .expect("live graph present");
        let loaded = store
            .load(session.id())
            .await
            .expect("cold load")
            .expect("session present");
        assert_eq!(loaded.messages(), session.messages());
        let replayed = loaded
            .transcript_history_state()
            .expect("replayed graph")
            .expect("replayed graph present");
        assert_eq!(replayed.commit_count(), 40);
        assert_eq!(replayed.retired_count(), live.retired_count());
        assert_eq!(replayed.graph_prefix(), live.graph_prefix());
        assert_eq!(replayed.rewrite_prefix(), live.rewrite_prefix());
        assert_eq!(
            replayed.commits().collect::<Vec<_>>(),
            live.commits().collect::<Vec<_>>()
        );

        // A fresh open re-activates head-canonical authority over the pruned
        // rows and cold-loads the same session.
        let path = store.path().to_path_buf();
        drop(incremental);
        drop(store);
        let reopened = SqliteSessionStore::open(&path).expect("reopen store");
        let reopened_incremental = self::incremental(&reopened);
        let activation = reopened_incremental
            .activate_head_canonical_store()
            .await
            .expect("activate over pruned rows");
        assert!(
            matches!(activation, HeadCanonicalStoreActivation::Activated(_)),
            "re-activation must cross the pruned session"
        );
        let reloaded = reopened
            .load(session.id())
            .await
            .expect("cold load after reopen")
            .expect("session present after reopen");
        assert_eq!(reloaded.messages(), session.messages());
        assert_eq!(
            reloaded
                .transcript_history_state()
                .expect("graph")
                .expect("graph present")
                .graph_prefix(),
            live.graph_prefix()
        );
    }

    #[tokio::test]
    async fn prepared_rewrite_persists_only_delta_rows_and_supports_linked_tail_append() {
        let (_dir, store) = temp_store();
        let incremental = incremental(&store);
        let mut session = Session::new();
        session.set_metadata("application", serde_json::json!({"value": 1}));
        for turn in 0..64 {
            session.push(user(&format!("turn {turn}")));
        }
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");
        let runtime_head = root.successor_head().clone();

        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 10, end: 11 },
                vec![user("replacement")],
                TranscriptRewriteReason::new("delta topology test"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("commit rewrite");
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &session,
            &runtime_head,
            runtime_head.clone(),
        )
        .expect("prepare rewrite");
        assert_eq!(rewrite.steps().len(), 1);
        assert!(rewrite.steps()[0].serialized_parent_suffix().is_empty());
        assert_eq!(rewrite.steps()[0].serialized_replacement().len(), 1);
        let rewrite_strand = rewrite.steps()[0].strand().clone();
        assert_eq!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await
                .expect("persist rewrite"),
            rewrite.successor_head_token()
        );
        assert_eq!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await
                .expect("exact rewrite retry"),
            rewrite.successor_head_token()
        );
        let replacement_only = store
            .load(session.id())
            .await
            .expect("replacement-only sparse head must cold replay")
            .expect("session present");
        assert_eq!(
            replacement_only.messages(),
            session.messages(),
            "an empty direct tail may end physically at the replacement span, below the logical head count"
        );
        assert_eq!(
            strand_row_count(store.path(), session.id(), &rewrite_strand),
            1
        );
        assert_eq!(strand_link_count(store.path(), session.id()), 1);
        assert_eq!(
            total_strand_rows(store.path(), session.id()),
            65,
            "one one-row rewrite must add one physical row, not another 64-row document"
        );

        rewrite
            .acknowledge_physical_projection(&mut session, rewrite.successor_head_token())
            .expect("acknowledge rewrite projection");
        session.push(user("linked tail"));
        let tail = PreparedHeadCanonicalMutation::prepare_intra_turn(
            &session,
            &runtime_head,
            rewrite.successor_head().clone(),
        )
        .expect("prepare linked tail");
        assert_eq!(tail.serialized_suffix().len(), 1);
        incremental
            .apply_prepared_head_canonical_mutation(&tail)
            .await
            .expect("append linked tail");
        tail.acknowledge_physical_projection(&mut session, tail.successor_head_token())
            .expect("acknowledge linked tail");

        assert_eq!(
            strand_row_count(store.path(), session.id(), &rewrite_strand),
            2
        );
        assert_eq!(
            total_strand_rows(store.path(), session.id()),
            66,
            "ordinary append on a linked head must add only its one tail row"
        );
        let replay_head = tail.successor_head().clone();
        let (decoded, loaded_links) = store
            .in_read_txn(move |tx| {
                let replayed = replay_head_canonical_rows_in_txn(
                    tx,
                    &replay_head,
                    HeadMetadataProjectionOwner::PhysicalHead,
                )?;
                Ok((
                    replayed.decoded_rewrite_count,
                    replayed.loaded_link_row_count,
                ))
            })
            .await
            .expect("bounded post-anchor replay");
        assert_eq!(
            decoded, 1,
            "ordinary materialization must decode only the one post-anchor rewrite"
        );
        assert_eq!(
            loaded_links, 1,
            "ordinary materialization must point-read only the active child link"
        );
        let loaded = store
            .load(session.id())
            .await
            .expect("load linked head")
            .expect("session present");
        assert_eq!(loaded.messages(), session.messages());
    }

    #[tokio::test]
    async fn ordinary_cold_load_skips_long_pre_anchor_rewrite_history() {
        let (_dir, store) = temp_store();
        let mut session = Session::new();
        for turn in 0..32 {
            session.push(user(&format!("turn {turn}")));
        }
        for generation in 0..24 {
            session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                    vec![user(&format!("summary {generation}"))],
                    TranscriptRewriteReason::new("bounded cold-load fixture"),
                    Some("unit-test".to_string()),
                    None,
                )
                .expect("commit fixture rewrite");
        }
        let expected_messages = session.messages().to_vec();
        let id = session.id().clone();
        let (layout, head) = layout_for_blob_session(&session).expect("prepare canonical layout");
        assert_eq!(
            head.row_lineage_anchor
                .as_ref()
                .expect("current bounded anchor")
                .rewrite_count(),
            head.rewrite_count
        );
        assert!(head.rewrite_count >= 24);
        let head_for_write = head.clone();
        let layout_for_write = layout.clone();
        store
            .in_write_txn(move |tx| {
                persist_blob_strand_layout_in_txn(tx, &id, &layout_for_write)?;
                let links = strand_links_in_txn(tx, &id)?;
                let settled = settle_resolved_strand_direct_in_txn(
                    tx,
                    &id,
                    &head_for_write.strand,
                    head_for_write.message_count,
                    &links,
                )?;
                let observed = SessionMessageRowPrefixAccumulator::from_serialized_rows(&settled)?;
                let anchor = head_for_write
                    .row_lineage_anchor
                    .as_ref()
                    .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
                if observed != *anchor.materialized_prefix() {
                    return Err(SessionStoreError::Corrupted(id.clone()));
                }
                write_head_row_only_in_txn(tx, &head_for_write)?;
                Ok(())
            })
            .await
            .expect("persist current canonical fixture");

        let head_for_cost = head.clone();
        let (decoded, loaded_links) = store
            .in_read_txn(move |tx| {
                let replayed = replay_head_canonical_rows_in_txn(
                    tx,
                    &head_for_cost,
                    HeadMetadataProjectionOwner::PhysicalHead,
                )?;
                assert_eq!(replayed.serialized_rows.len(), expected_messages.len());
                Ok((
                    replayed.decoded_rewrite_count,
                    replayed.loaded_link_row_count,
                ))
            })
            .await
            .expect("bounded replay");
        assert_eq!(
            decoded, 0,
            "a current anchor must make all preceding rewrite rows invisible to ordinary load"
        );
        assert_eq!(
            loaded_links, 0,
            "a settled current anchor must not load any historical topology"
        );
        assert!(
            strand_link_count(store.path(), session.id()) > 0,
            "the cost probe must retain historical links so zero loaded links cannot be an empty-history artifact"
        );

        // The current lineage anchor is the store-issued authority for an
        // ordinary load. Pre-anchor rewrite edges and links are intentionally
        // outside this bounded read; explicit history/audit operations own
        // their validation. Legal representation-only changes such as trailing
        // JSON whitespace are likewise not a second semantic authority.
        // Structural row continuity remains mandatory.
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "DELETE FROM session_strand_messages
             WHERE session_id = ?1 AND strand = ?2 AND seq = 0",
            params![session.id().to_string(), head.strand.as_str()],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            store.load(session.id()).await,
            Err(SessionStoreError::Corrupted(corrupted)) if corrupted == *session.id()
        ));
    }

    #[tokio::test]
    async fn prepared_rewrites_rotate_and_settle_the_active_topology_budget() {
        let (_dir, store) = temp_store();
        let incremental = incremental(&store);
        let mut session = Session::new();
        session.set_metadata("application", serde_json::json!({"value": 1}));
        for turn in 0..16 {
            session.push(user(&format!("turn {turn}")));
        }
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");
        let mut observed_head = root.successor_head().clone();

        let rewrite_total = SESSION_ROW_LINEAGE_REBASE_INTERVAL + 8;
        for generation in 0..rewrite_total {
            session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                    vec![user(&format!("summary {generation}"))],
                    TranscriptRewriteReason::new("active topology budget probe"),
                    Some("unit-test".to_string()),
                    None,
                )
                .expect("commit rewrite");
            let runtime_boundary_head = observed_head.clone();
            let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
                &session,
                &runtime_boundary_head,
                observed_head,
            )
            .expect("prepare bounded rewrite");
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await
                .expect("persist bounded rewrite");
            if generation + 1 == SESSION_ROW_LINEAGE_REBASE_INTERVAL {
                incremental
                    .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                    .await
                    .expect("settled anchor rewrite retries exactly");
            }
            rewrite
                .acknowledge_physical_projection(&mut session, rewrite.successor_head_token())
                .expect("acknowledge rewrite");
            observed_head = rewrite.successor_head().clone();
        }

        let anchor = observed_head
            .row_lineage_anchor
            .as_ref()
            .expect("bounded row-lineage anchor");
        assert_eq!(
            anchor.rewrite_count(),
            SESSION_ROW_LINEAGE_REBASE_INTERVAL,
            "the interval rewrite must rotate the store-issued replay origin"
        );
        let replay_head = observed_head.clone();
        let (decoded, loaded_links) = store
            .in_read_txn(move |tx| {
                let replayed = replay_head_canonical_rows_in_txn(
                    tx,
                    &replay_head,
                    HeadMetadataProjectionOwner::PhysicalHead,
                )?;
                Ok((
                    replayed.decoded_rewrite_count,
                    replayed.loaded_link_row_count,
                ))
            })
            .await
            .expect("bounded active-topology replay");
        assert_eq!(decoded, 8);
        assert_eq!(
            loaded_links, 8,
            "ordinary replay must see only post-anchor active links"
        );
        assert!(
            usize::try_from(strand_link_count(store.path(), session.id())).unwrap() > loaded_links,
            "historical links must exist without being loaded by ordinary resume"
        );
        let named_id = session.id().clone();
        let named_strand = observed_head.strand.clone();
        let named_count = observed_head.message_count;
        let (named_messages, named_link_rows) = store
            .in_read_txn(move |tx| {
                strand_messages_with_bounded_topology_in_txn(
                    tx,
                    &named_id,
                    &named_strand,
                    0..named_count,
                    head_row_in_txn(tx, &named_id)?.unwrap(),
                )
            })
            .await
            .expect("bounded named-strand read");
        assert_eq!(named_messages, session.messages());
        assert_eq!(
            named_link_rows, 8,
            "load_messages must point-read only post-anchor active link rows"
        );
        let loaded = store
            .load(session.id())
            .await
            .expect("load bounded topology")
            .expect("session present");
        assert_eq!(loaded.messages(), session.messages());
    }

    #[tokio::test]
    async fn prepared_rewrite_exact_retry_point_checks_every_named_row_and_link() {
        let (_dir, store) = temp_store();
        let incremental = incremental(&store);
        let mut session = Session::new();
        for turn in 0..8 {
            session.push(user(&format!("turn {turn}")));
        }
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).expect("prepare root");
        incremental
            .apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist root");
        let runtime_head = root.successor_head().clone();
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge root");

        session.push(user("parent append"));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 2, end: 3 },
                vec![user("replacement")],
                TranscriptRewriteReason::new("named retry effects"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("commit rewrite");
        session.push(user("successor tail"));
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &session,
            &runtime_head,
            runtime_head.clone(),
        )
        .expect("prepare rewrite with parent and successor suffixes");
        assert_eq!(rewrite.steps().len(), 1);
        let step = &rewrite.steps()[0];
        assert_eq!(step.serialized_parent_suffix().len(), 1);
        assert_eq!(step.serialized_replacement().len(), 1);
        assert_eq!(rewrite.serialized_tail().len(), 1);
        incremental
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("persist prepared rewrite");

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_strand_messages SET message_json = X'7B7D'
             WHERE session_id = ?1 AND strand = ?2 AND seq = ?3",
            params![
                session.id().to_string(),
                step.parent_strand().as_str(),
                i64::try_from(step.parent_base_seq()).unwrap()
            ],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        assert!(matches!(
            store.load(session.id()).await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_strand_messages SET message_json = ?4
             WHERE session_id = ?1 AND strand = ?2 AND seq = ?3",
            params![
                session.id().to_string(),
                step.parent_strand().as_str(),
                i64::try_from(step.parent_base_seq()).unwrap(),
                &step.serialized_parent_suffix()[0]
            ],
        )
        .unwrap();
        drop(conn);

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_strand_messages SET message_json = X'7B7D'
             WHERE session_id = ?1 AND strand = ?2 AND seq = ?3",
            params![
                session.id().to_string(),
                step.strand().as_str(),
                i64::try_from(step.link_splice().splice_start).unwrap()
            ],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_strand_messages SET message_json = ?4
             WHERE session_id = ?1 AND strand = ?2 AND seq = ?3",
            params![
                session.id().to_string(),
                step.strand().as_str(),
                i64::try_from(step.link_splice().splice_start).unwrap(),
                &step.serialized_replacement()[0]
            ],
        )
        .unwrap();
        drop(conn);

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_strand_messages SET message_json = X'7B7D'
             WHERE session_id = ?1 AND strand = ?2 AND seq = ?3",
            params![
                session.id().to_string(),
                rewrite.successor_head().strand.as_str(),
                i64::try_from(rewrite.tail_base_seq()).unwrap()
            ],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_strand_messages SET message_json = ?4
             WHERE session_id = ?1 AND strand = ?2 AND seq = ?3",
            params![
                session.id().to_string(),
                rewrite.successor_head().strand.as_str(),
                i64::try_from(rewrite.tail_base_seq()).unwrap(),
                &rewrite.serialized_tail()[0]
            ],
        )
        .unwrap();
        drop(conn);

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_strand_links SET successor = 'corrupt'
             WHERE session_id = ?1 AND strand = ?2",
            params![session.id().to_string(), step.strand().as_str()],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_strand_links SET successor = ?3
             WHERE session_id = ?1 AND strand = ?2",
            params![
                session.id().to_string(),
                step.strand().as_str(),
                step.parent_strand().as_str()
            ],
        )
        .unwrap();
        drop(conn);

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_rewrites SET commit_json = X'7B7D'
             WHERE session_id = ?1 AND rewrite_idx = ?2",
            params![
                session.id().to_string(),
                i64::try_from(runtime_head.rewrite_count).unwrap()
            ],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_rewrites SET commit_json = ?3
             WHERE session_id = ?1 AND rewrite_idx = ?2",
            params![
                session.id().to_string(),
                i64::try_from(runtime_head.rewrite_count).unwrap(),
                serde_json::to_vec(step.commit()).unwrap()
            ],
        )
        .unwrap();
        drop(conn);

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_rewrites SET graph_edge_json = X'7B7D'
             WHERE session_id = ?1 AND rewrite_idx = ?2",
            params![
                session.id().to_string(),
                i64::try_from(runtime_head.rewrite_count).unwrap()
            ],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        assert!(matches!(
            store.load(session.id()).await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_rewrites SET graph_edge_json = ?3
             WHERE session_id = ?1 AND rewrite_idx = ?2",
            params![
                session.id().to_string(),
                i64::try_from(runtime_head.rewrite_count).unwrap(),
                step.serialized_graph_edge()
            ],
        )
        .unwrap();
        drop(conn);

        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_heads SET head_json = X'7B7D' WHERE session_id = ?1",
            params![session.id().to_string()],
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await,
            Err(SessionStoreError::Corrupted(id)) if id == *session.id()
        ));
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "UPDATE session_heads SET head_json = ?2 WHERE session_id = ?1",
            params![
                session.id().to_string(),
                serde_json::to_vec(rewrite.successor_head()).unwrap()
            ],
        )
        .unwrap();
        drop(conn);

        assert_eq!(
            incremental
                .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
                .await
                .expect("all restored named effects retry exactly"),
            rewrite.successor_head_token()
        );
    }

    #[tokio::test]
    async fn canonical_head_is_row_only_and_never_synthesizes_for_blob_only() {
        let (_dir, store) = temp_store();

        // WholeBlob session: plain save writes the document row; no canonical head
        // row exists.
        let mut blob_session = Session::new();
        blob_session.push(user("blob one"));
        store.save(&blob_session).await.unwrap();
        assert!(blob_row_bytes(store.path(), blob_session.id()).is_some());

        let inc = incremental(&store);
        // `load_head` still synthesizes (compat contract, unchanged)...
        assert!(inc.load_head(blob_session.id()).await.unwrap().is_some());
        // ...but the canonical probe must answer None without synthesizing.
        assert!(
            inc.load_canonical_head(blob_session.id())
                .await
                .unwrap()
                .is_none(),
            "a blob-only session has no canonical head row"
        );
        {
            let conn = open_connection(store.path()).unwrap();
            let heads: i64 = conn
                .query_row("SELECT COUNT(*) FROM session_heads", [], |row| row.get(0))
                .unwrap();
            assert_eq!(heads, 0, "the canonical probe must not write");
        }

        // Absent session: None, not an error.
        assert!(
            inc.load_canonical_head(&SessionId::new())
                .await
                .unwrap()
                .is_none()
        );

        // Head-canonical session: the canonical probe serves exactly the
        // persisted head row (== load_head for a head-canonical session).
        let mut head_session = Session::new();
        head_session.push(user("head one"));
        head_session.push(user("head two"));
        let saved_head = seed_incremental(&inc, &head_session).await;
        let canonical = inc
            .load_canonical_head(head_session.id())
            .await
            .unwrap()
            .expect("head-canonical session must advertise its head row");
        assert_eq!(canonical, saved_head);
        assert_eq!(
            Some(canonical),
            inc.load_head(head_session.id()).await.unwrap(),
            "for a head-canonical session the canonical probe equals load_head"
        );
    }

    #[tokio::test]
    async fn rewrite_commits_serve_adopted_commit_rows_without_bodies() {
        let (_dir, store) = temp_store();
        let inc = incremental(&store);
        let mut session = Session::new();
        session.push(user("one"));
        session.push(user("two"));
        let root = PreparedHeadCanonicalMutation::prepare_root(&session)
            .expect("prepare exact component-rooted session");
        inc.apply_prepared_head_canonical_mutation(&root)
            .await
            .expect("persist exact component-rooted session");
        root.acknowledge_session(&mut session, root.successor_head_token())
            .expect("acknowledge exact component roots");
        let head = root.successor_head().clone();
        assert!(
            inc.load_rewrite_commits(session.id())
                .await
                .unwrap()
                .is_empty()
        );

        let commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                vec![user("[compacted] summary")],
                TranscriptRewriteReason::new("compaction"),
                Some("test".to_string()),
                None,
            )
            .unwrap();
        let rewrite =
            PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(&session, &head, head.clone())
                .expect("prepare exact compact rewrite");

        // Preparing a carrier is side-effect free. The commit view changes
        // only when the singular prepared mutation atomically installs the
        // exact replay edge and successor head.
        assert!(
            inc.load_rewrite_commits(session.id())
                .await
                .unwrap()
                .is_empty(),
            "an uncommitted prepared rewrite must not be served"
        );
        inc.apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("atomically persist exact rewrite carrier");
        let commits = inc.load_rewrite_commits(session.id()).await.unwrap();
        assert_eq!(commits, vec![commit]);
        assert_eq!(
            commits,
            inc.load_rewrites(session.id())
                .await
                .unwrap()
                .into_iter()
                .map(|record| record.commit)
                .collect::<Vec<_>>(),
            "the commit view must equal load_rewrites' commits"
        );
    }

    #[tokio::test]
    async fn direct_tail_accepts_text_and_preserves_sql_errors_after_invalid_json() {
        let (_dir, store) = temp_store();
        let inc = incremental(&store);
        let mut session = Session::new();
        for text in ["old", "middle", "last"] {
            session.push(user(text));
        }
        let head = seed_incremental(&inc, &session).await;
        let id = session.id();
        let conn = Connection::open(store.path()).unwrap();
        conn.execute_batch(
            "UPDATE session_strand_messages SET message_json=x'7b' WHERE seq=0;
             UPDATE session_strand_messages SET message_json=CAST(message_json AS TEXT) WHERE seq=1;"
        ).unwrap();
        assert_eq!(
            inc.load_messages(id, &head.strand, 1..3).await.unwrap(),
            session.messages()[1..]
        );
        assert!(matches!(
            inc.load_messages(id, &head.strand, 0..3).await,
            Err(SessionStoreError::Corrupted(_))
        ));
        assert!(matches!(
            inc.load_messages(id, &head.strand, 1..4).await,
            Err(SessionStoreError::Corrupted(_))
        ));
        conn.execute(
            "UPDATE session_strand_messages SET message_json=7 WHERE seq=2",
            [],
        )
        .unwrap();
        let before = inc.load_messages(id, &head.strand, 2..3).await.unwrap_err();
        let after = inc.load_messages(id, &head.strand, 0..3).await.unwrap_err();
        assert!(!matches!(before, SessionStoreError::Corrupted(_)));
        assert_eq!(format!("{before:?}"), format!("{after:?}"));
        conn.execute("UPDATE session_heads SET cas_token='wrong'", [])
            .unwrap();
        assert!(matches!(
            inc.load_messages(id, &head.strand, 1..2).await,
            Err(SessionStoreError::Corrupted(_))
        ));
    }

    #[tokio::test]
    async fn incremental_append_and_load_round_trip() {
        let (_dir, store) = temp_store();
        let inc = incremental(&store);
        let mut session = Session::new();
        session.push(user("one"));
        session.push(user("two"));
        seed_incremental(&inc, &session).await;

        let root = TranscriptStrandId::root();
        let loaded = inc.load_messages(session.id(), &root, 0..2).await.unwrap();
        assert_eq!(loaded.len(), 2);

        // Identical re-append is idempotent Ok.
        inc.append_messages(session.id(), &root, 0, session.messages())
            .await
            .expect("identical re-append must be idempotent");
        assert_eq!(strand_row_count(store.path(), session.id(), &root), 2);

        // base_seq gap fails closed.
        let err = inc
            .append_messages(session.id(), &root, 5, &[user("gap")])
            .await
            .expect_err("gap append must be rejected");
        assert!(
            matches!(err, SessionStoreError::TranscriptContinuityViolation { .. }),
            "unexpected error: {err}"
        );

        // Divergent bytes at an existing (strand, seq) fail closed.
        let err = inc
            .append_messages(session.id(), &root, 0, &[user("DIVERGENT")])
            .await
            .expect_err("divergent overwrite must be rejected");
        assert!(
            matches!(err, SessionStoreError::TranscriptContinuityViolation { .. }),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn incremental_save_head_guards() {
        let (_dir, store) = temp_store();
        let inc = incremental(&store);
        let mut session = Session::new();
        session.push(user("one"));
        session.push(user("two"));
        let head = seed_incremental(&inc, &session).await;

        // Create on an existing row conflicts.
        let err = inc
            .save_head(&head, SessionHeadCas::Create)
            .await
            .expect_err("Create over an existing head must conflict");
        assert!(matches!(
            err,
            SessionStoreError::TranscriptRevisionConflict { .. }
        ));

        // Stale IfToken conflicts.
        let err = inc
            .save_head(
                &head,
                SessionHeadCas::IfToken("head-sha256:stale".to_string()),
            )
            .await
            .expect_err("stale token must conflict");
        assert!(matches!(
            err,
            SessionStoreError::TranscriptRevisionConflict { .. }
        ));

        let token = session_head_cas_token(&head).unwrap();

        // Same-strand shrink is a MonotonicityViolation.
        let mut shrunk_session = Session::with_id(session.id().clone());
        shrunk_session.push(user("one"));
        let shrunk =
            SessionHead::from_session(&shrunk_session, TranscriptStrandId::root(), 0).unwrap();
        let err = inc
            .save_head(&shrunk, SessionHeadCas::IfToken(token.clone()))
            .await
            .expect_err("same-strand shrink must be rejected");
        assert!(matches!(
            err,
            SessionStoreError::MonotonicityViolation { .. }
        ));

        // Head pointing past persisted rows is rejected.
        let mut extended_session = session.clone();
        extended_session.push(user("three"));
        let past =
            SessionHead::from_session(&extended_session, TranscriptStrandId::root(), 0).unwrap();
        let err = inc
            .save_head(&past, SessionHeadCas::IfToken(token.clone()))
            .await
            .expect_err("head past persisted rows must be rejected");
        assert!(matches!(
            err,
            SessionStoreError::InvalidTranscriptRewrite { .. }
        ));

        // Strand-switch to a fully covered strand is Ok.
        let rebased = TranscriptStrandId::rebase("switch-target");
        inc.append_messages(session.id(), &rebased, 0, session.messages())
            .await
            .unwrap();
        let switched = SessionHead::from_session(&session, rebased, 0).unwrap();
        inc.save_head(&switched, SessionHeadCas::IfToken(token))
            .await
            .expect("strand switch to a covered strand must be accepted");
    }

    fn compacted_fixture() -> (Session, Session, meerkat_core::TranscriptRewriteCommit) {
        let mut parent = Session::new();
        parent.push(user("turn one"));
        parent.push(user("turn two"));
        parent.push(user("turn three"));
        parent.push(user("turn four"));
        let mut compacted = parent.clone();
        let commit = compacted
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 4 },
                vec![
                    user("[Context compacted] summary"),
                    user("turn four retained"),
                ],
                TranscriptRewriteReason::new("compaction"),
                Some("test".to_string()),
                None,
            )
            .unwrap();
        (parent, compacted, commit)
    }

    fn record_for(
        session: &Session,
        commit: &meerkat_core::TranscriptRewriteCommit,
    ) -> TranscriptRewriteRecord {
        let parent = session
            .transcript_revision_body(&commit.parent_revision)
            .unwrap()
            .expect("parent body");
        let child = session
            .transcript_revision_body(&commit.revision)
            .unwrap()
            .expect("child body");
        TranscriptRewriteRecord::new(commit.clone(), parent, child).unwrap()
    }

    fn released_exact_splice_document() -> Vec<u8> {
        fn revision(messages: &[Message]) -> String {
            transcript_messages_digest(messages).expect("digest released revision")
        }

        fn released_commit(
            parent: &[Message],
            child: &[Message],
            start: usize,
            end: usize,
            reason: &str,
        ) -> serde_json::Value {
            let commit = TranscriptRewriteCommit {
                rewrite_generation: 0,
                parent_revision: revision(parent),
                revision: revision(child),
                selection: TranscriptRewriteSelection::MessageRange { start, end },
                original_span_digest: transcript_messages_digest(&parent[start..end])
                    .expect("digest released original span"),
                replacement_digest: transcript_messages_digest(
                    &child[start..start + child.len() - (parent.len() - (end - start))],
                )
                .expect("digest released replacement"),
                messages_before: parent.len(),
                messages_after: child.len(),
                reason: TranscriptRewriteReason::new(reason),
                actor: Some("released-fixture".to_string()),
                committed_at: SystemTime::UNIX_EPOCH,
            };
            let mut value = serde_json::to_value(commit).expect("serialize released commit");
            value
                .as_object_mut()
                .expect("released commit object")
                .remove("rewrite_generation");
            value
        }

        let anchor = vec![
            user("retained prefix"),
            user("base row"),
            user("retained suffix"),
        ];
        let mut first = anchor.clone();
        first[1] = user("first rewrite");
        let mut second_parent = first.clone();
        second_parent[1] = user("imported arbitrary-role splice");
        second_parent.push(user("appended parent row"));
        let mut second = second_parent.clone();
        second[2] = user("second rewrite");
        let anchor_revision = revision(&anchor);
        let first_revision = revision(&first);
        let second_parent_revision = revision(&second_parent);
        let second_revision = revision(&second);
        let created_at = serde_json::to_value(SystemTime::UNIX_EPOCH).expect("serialize time");
        let revisions = [
            (&anchor, None),
            (&first, Some(anchor_revision)),
            (&second_parent, Some(first_revision)),
            (&second, Some(second_parent_revision)),
        ]
        .into_iter()
        .map(|(messages, parent_revision)| {
            serde_json::json!({
                "revision": revision(messages),
                "parent_revision": parent_revision,
                "messages": messages,
                "created_at": created_at.clone(),
            })
        })
        .collect::<Vec<_>>();
        let history = serde_json::json!({
            "head": second_revision,
            "commits": [
                released_commit(&anchor, &first, 1, 2, "released edit one"),
                released_commit(&second_parent, &second, 2, 3, "released edit two"),
            ],
            "revisions": revisions,
            "digest_format": 2,
        });
        let mut envelope = serde_json::to_value(Session::new()).expect("serialize envelope");
        envelope["version"] = serde_json::json!(2);
        envelope["messages"] = serde_json::to_value(&second).expect("serialize live messages");
        envelope["metadata"] = serde_json::json!({
            (meerkat_core::SESSION_TRANSCRIPT_HISTORY_STATE_KEY): history,
        });
        serde_json::to_vec(&envelope).expect("serialize released fixture")
    }

    fn imported_released_exact_splice_session() -> Session {
        meerkat_core::import_released_0810_session(&released_exact_splice_document())
            .expect("released importer accepts exact store-authorized splice fixture")
            .into_parts()
            .0
    }

    fn released_v2_file(path: &Path) -> Connection {
        let mut connection = Connection::open(path).expect("open released fixture database");
        let transaction = connection
            .transaction()
            .expect("released schema transaction");
        build_released_0_8_10_session_schema(&transaction).expect("install released schema");
        transaction.commit().expect("commit released schema");
        connection
            .execute_batch(
                "CREATE TABLE meerkat_schema (
                     domain TEXT PRIMARY KEY,
                     version INTEGER NOT NULL
                 );
                 INSERT INTO meerkat_schema VALUES ('session-store', 2);",
            )
            .expect("stamp released schema ledger");
        connection
    }

    fn insert_released_blob_row(connection: &Connection, source_document: &[u8]) -> Session {
        let imported = meerkat_core::import_released_0810_session(source_document)
            .expect("released blob source imports")
            .into_parts()
            .0;
        let source: serde_json::Value =
            serde_json::from_slice(source_document).expect("decode released blob source");
        let metadata = source
            .get("metadata")
            .and_then(serde_json::Value::as_object)
            .expect("released blob metadata");
        connection
            .execute(
                "INSERT INTO sessions (
                     session_id, created_at_ms, updated_at_ms, message_count,
                     total_tokens, metadata_json, session_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    imported.id().to_string(),
                    system_time_millis(imported.created_at()),
                    system_time_millis(imported.updated_at()),
                    i64::try_from(
                        source
                            .get("messages")
                            .and_then(serde_json::Value::as_array)
                            .expect("released blob messages")
                            .len()
                    )
                    .expect("released message count"),
                    i64::try_from(imported.total_tokens()).expect("released token count"),
                    serde_json::to_string(metadata).expect("released metadata JSON"),
                    source_document,
                ],
            )
            .expect("insert released blob row");
        imported
    }

    fn insert_released_rewrite_head(connection: &mut Connection, session: &Session) -> SessionHead {
        let history = session
            .validated_transcript_history_state()
            .expect("released fixture current history validates")
            .expect("released fixture carries rewrite history");
        let layout =
            strand_layout_for_history(session, Some(&history)).expect("lay out released history");
        assert_eq!(layout.rewrites.len(), 2);

        let transaction = connection.transaction().expect("released head transaction");
        let mut released_source = TranscriptStrandId::root();
        let mut released_head_strand = released_source.clone();
        for (index, expected) in layout.rewrites.iter().enumerate() {
            let parent = history
                .materialize_rewrite_parent(&expected.commit)
                .expect("materialize released parent")
                .messages;
            let child = history
                .materialize_rewrite_child(&expected.commit)
                .expect("materialize released child")
                .messages;
            let released_parent = match &expected.parent_transition {
                PreparedHeadCanonicalParentTransition::ExactAppend => released_source.clone(),
                PreparedHeadCanonicalParentTransition::ExactSplice(_) => {
                    TranscriptStrandId::rebase(&expected.commit.parent_revision)
                }
            };
            let mut released_commit = expected.commit.clone();
            released_commit.rewrite_generation = 0;
            let released_child = TranscriptStrandId::from_rewrite(&released_commit);
            insert_strand_rows_in_txn(&transaction, session.id(), &released_parent, 0, &parent)
                .expect("insert released parent body");
            insert_strand_rows_in_txn(&transaction, session.id(), &released_child, 0, &child)
                .expect("insert released child body");
            let mut commit_json =
                serde_json::to_value(&released_commit).expect("serialize released commit");
            commit_json
                .as_object_mut()
                .expect("released commit object")
                .remove("rewrite_generation");
            transaction
                .execute(
                    "INSERT INTO session_rewrites (
                         session_id, rewrite_idx, parent_strand, parent_len,
                         strand, strand_len, commit_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        session.id().to_string(),
                        i64::try_from(index).expect("released rewrite index"),
                        released_parent.as_str(),
                        i64::try_from(parent.len()).expect("released parent length"),
                        released_child.as_str(),
                        i64::try_from(child.len()).expect("released child length"),
                        serde_json::to_vec(&commit_json).expect("released commit bytes"),
                        now_millis(),
                    ],
                )
                .expect("insert released rewrite row");
            supersede_strand_in_txn(
                &transaction,
                session.id(),
                &released_parent,
                &released_child,
            )
            .expect("install released supersession link");
            released_source = released_child.clone();
            released_head_strand = released_child;
        }

        let projected =
            SessionHead::from_session(session, released_head_strand, layout.rewrites.len() as u64)
                .expect("project released head");
        let mut released_head_json =
            serde_json::to_value(&projected).expect("serialize projected head");
        let released_head = released_head_json
            .as_object_mut()
            .expect("released head object");
        released_head.insert("version".to_string(), serde_json::json!(2));
        for current_only in [
            "message_row_prefix",
            "row_lineage_anchor",
            "rewrite_prefix",
            "graph_prefix",
            "realtime_event_prefix",
            "metadata_identity",
        ] {
            released_head.remove(current_only);
        }
        let released_head: SessionHead =
            serde_json::from_value(released_head_json).expect("decode exact released head shape");
        let released_head_bytes =
            serde_json::to_vec(&released_head).expect("serialize exact released head bytes");
        let released_token = format!("head-sha256:{:x}", Sha256::digest(&released_head_bytes));
        transaction
            .execute(
                "INSERT INTO session_heads (
                     session_id, version, strand, head_revision, message_count,
                     rewrite_count, total_tokens, created_at_ms, updated_at_ms,
                     metadata_json, head_json, cas_token
                 ) VALUES (?1, 2, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    released_head.id.to_string(),
                    released_head.strand.as_str(),
                    released_head.head_revision,
                    i64::try_from(released_head.message_count).expect("released head count"),
                    i64::try_from(released_head.rewrite_count).expect("released rewrite count"),
                    i64::try_from(released_head.usage.total_tokens())
                        .expect("released head token count"),
                    system_time_millis(released_head.created_at),
                    system_time_millis(released_head.updated_at),
                    serde_json::to_string(&released_head.metadata).expect("released head metadata"),
                    released_head_bytes,
                    released_token,
                ],
            )
            .expect("write exact released head");
        transaction
            .commit()
            .expect("commit released rewrite fixture");
        released_head
    }

    fn released_prompt_row(generation: usize) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "role": "system",
            "content": format!("Example prompt generation {generation}"),
            "mutation_kind": "explicit_build",
            "created_at": "2026-07-30T13:43:00Z",
        }))
        .expect("serialize exact released prompt row")
    }

    fn released_rows_digest(rows: &[Vec<u8>]) -> String {
        meerkat_core::released_0810_transcript_serialized_rows_digest(rows)
            .expect("digest exact released rows")
    }

    fn insert_released_prompt_rewrite_chain(
        connection: &mut Connection,
        rewrite_count: usize,
    ) -> (SessionId, SessionHead) {
        assert!(rewrite_count > 0, "released prompt chain must be non-empty");
        let id = SessionId::new();
        let transaction = connection
            .transaction()
            .expect("released prompt-chain transaction");
        let mut parent_row = released_prompt_row(0);
        let mut parent_revision = released_rows_digest(std::slice::from_ref(&parent_row));
        let mut parent_strand = TranscriptStrandId::root();

        transaction
            .execute(
                "INSERT INTO session_strand_messages (
                     session_id, strand, seq, message_json, created_at_ms
                 ) VALUES (?1, ?2, 0, ?3, ?4)",
                params![
                    id.to_string(),
                    parent_strand.as_str(),
                    &parent_row,
                    now_millis(),
                ],
            )
            .expect("insert released prompt anchor");

        for index in 0..rewrite_count {
            let child_row = released_prompt_row(index + 1);
            let child_revision = released_rows_digest(std::slice::from_ref(&child_row));
            let commit = TranscriptRewriteCommit {
                rewrite_generation: 0,
                parent_revision: parent_revision.clone(),
                revision: child_revision.clone(),
                selection: TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                original_span_digest: parent_revision.clone(),
                replacement_digest: child_revision.clone(),
                messages_before: 1,
                messages_after: 1,
                reason: TranscriptRewriteReason::new(format!(
                    "released prompt refresh {}",
                    index + 1
                )),
                actor: Some("released-example-fixture".to_string()),
                committed_at: SystemTime::UNIX_EPOCH,
            };
            let child_strand = TranscriptStrandId::from_rewrite(&commit);
            transaction
                .execute(
                    "INSERT INTO session_strand_messages (
                         session_id, strand, seq, message_json, created_at_ms
                     ) VALUES (?1, ?2, 0, ?3, ?4)",
                    params![
                        id.to_string(),
                        child_strand.as_str(),
                        &child_row,
                        now_millis(),
                    ],
                )
                .expect("insert released prompt child");
            let mut commit_json =
                serde_json::to_value(&commit).expect("serialize released prompt commit");
            commit_json
                .as_object_mut()
                .expect("released prompt commit object")
                .remove("rewrite_generation");
            transaction
                .execute(
                    "INSERT INTO session_rewrites (
                         session_id, rewrite_idx, parent_strand, parent_len,
                         strand, strand_len, commit_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 1, ?4, 1, ?5, ?6)",
                    params![
                        id.to_string(),
                        i64::try_from(index).expect("released prompt rewrite index"),
                        parent_strand.as_str(),
                        child_strand.as_str(),
                        serde_json::to_vec(&commit_json)
                            .expect("serialize released prompt commit bytes"),
                        now_millis(),
                    ],
                )
                .expect("insert released prompt rewrite");
            supersede_strand_in_txn(&transaction, &id, &parent_strand, &child_strand)
                .expect("install released prompt supersession");
            parent_row = child_row;
            parent_revision = child_revision;
            parent_strand = child_strand;
        }

        let final_message: Message =
            serde_json::from_slice(&parent_row).expect("decode released prompt endpoint");
        let mut final_session = Session::with_id(id.clone());
        final_session.push(final_message);
        let mut released_head =
            SessionHead::from_session(&final_session, TranscriptStrandId::root(), 0)
                .expect("project released prompt envelope");
        released_head.version = 2;
        released_head.strand = parent_strand;
        released_head.head_revision = parent_revision;
        released_head.rewrite_count =
            u64::try_from(rewrite_count).expect("released prompt rewrite count");
        released_head.message_row_prefix = None;
        released_head.row_lineage_anchor = None;
        released_head.rewrite_prefix = TranscriptRewritePrefixAccumulator::empty();
        released_head.graph_prefix = None;
        released_head.realtime_event_prefix = None;
        released_head.metadata_identity = None;
        let released_head_bytes =
            serde_json::to_vec(&released_head).expect("serialize released prompt head");
        let released_token = format!("head-sha256:{:x}", Sha256::digest(&released_head_bytes));
        transaction
            .execute(
                "INSERT INTO session_heads (
                     session_id, version, strand, head_revision, message_count,
                     rewrite_count, total_tokens, created_at_ms, updated_at_ms,
                     metadata_json, head_json, cas_token
                 ) VALUES (?1, 2, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id.to_string(),
                    released_head.strand.as_str(),
                    released_head.head_revision,
                    i64::try_from(rewrite_count).expect("released prompt rewrite count"),
                    i64::try_from(released_head.usage.total_tokens())
                        .expect("released prompt token count"),
                    system_time_millis(released_head.created_at),
                    system_time_millis(released_head.updated_at),
                    serde_json::to_string(&released_head.metadata)
                        .expect("released prompt metadata"),
                    released_head_bytes,
                    released_token,
                ],
            )
            .expect("write released prompt head");
        transaction
            .commit()
            .expect("commit released prompt-chain fixture");
        (id, released_head)
    }

    fn replace_all_bytes(haystack: &mut Vec<u8>, needle: &[u8], replacement: &[u8]) -> usize {
        let mut replaced = 0;
        let mut cursor = 0;
        while let Some(offset) = haystack[cursor..]
            .windows(needle.len())
            .position(|candidate| candidate == needle)
        {
            let start = cursor + offset;
            haystack.splice(start..start + needle.len(), replacement.iter().copied());
            cursor = start + replacement.len();
            replaced += 1;
        }
        replaced
    }

    fn released_tool_message(name: &str, raw: &str) -> Message {
        Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::ToolUse {
                id: "tool-1".to_string(),
                name: name.to_string(),
                args: serde_json::value::RawValue::from_string(raw.to_string())
                    .expect("valid released tool arguments"),
                meta: None,
            }],
            StopReason::ToolUse,
        ))
    }

    fn released_tool_row(message: &Message, canonical_raw: &str, released_raw: &str) -> Vec<u8> {
        let mut row = serde_json::to_vec(message).expect("serialize released tool row");
        let replacements =
            replace_all_bytes(&mut row, canonical_raw.as_bytes(), released_raw.as_bytes());
        assert_eq!(replacements, 1, "fixture must replace one raw payload");
        row
    }

    fn released_tool_digest(message: &Message, canonical_raw: &str, released_raw: &str) -> String {
        let mut canonical = message.clone();
        assert!(matches!(canonical, Message::BlockAssistant(_)));
        if let Message::BlockAssistant(assistant) = &mut canonical {
            assistant.identity = Default::default();
            assistant.created_at = chrono::DateTime::UNIX_EPOCH;
        }
        let mut bytes =
            serde_json::to_vec(&[canonical]).expect("serialize released tool digest form");
        let replacements = replace_all_bytes(
            &mut bytes,
            canonical_raw.as_bytes(),
            released_raw.as_bytes(),
        );
        assert_eq!(
            replacements, 1,
            "fixture must replace one digest raw payload"
        );
        format!("sha256:{:x}", Sha256::digest(bytes))
    }

    fn insert_exact_released_strand_row(
        transaction: &Transaction<'_>,
        id: &SessionId,
        strand: &TranscriptStrandId,
        row: &[u8],
    ) {
        transaction
            .execute(
                "INSERT INTO session_strand_messages (
                     session_id, strand, seq, message_json, created_at_ms
                 ) VALUES (?1, ?2, 0, ?3, ?4)",
                params![id.to_string(), strand.as_str(), row, now_millis()],
            )
            .expect("insert exact released strand row");
    }

    fn insert_released_raw_collapse_head(
        connection: &mut Connection,
        retain_semantic_tail: bool,
    ) -> (SessionId, String) {
        let canonical_raw = r#"{"a":2,"z":1}"#;
        let released_raw = r#"{"z":1,"a":2}"#;
        let parent = released_tool_message("opaque", released_raw);
        let collapsed = released_tool_message("opaque", canonical_raw);
        let final_message = if retain_semantic_tail {
            released_tool_message("opaque-revised", released_raw)
        } else {
            collapsed.clone()
        };
        let parent_revision = released_tool_digest(&parent, canonical_raw, released_raw);
        let collapsed_revision = released_tool_digest(&collapsed, canonical_raw, canonical_raw);
        let final_revision = if retain_semantic_tail {
            released_tool_digest(&final_message, canonical_raw, released_raw)
        } else {
            collapsed_revision.clone()
        };
        assert_ne!(parent_revision, collapsed_revision);
        assert_eq!(
            transcript_messages_digest(std::slice::from_ref(&parent))
                .expect("current parent digest"),
            transcript_messages_digest(std::slice::from_ref(&collapsed))
                .expect("current collapsed digest"),
            "the first released occurrence differs only by RawValue spelling"
        );

        let commit = |parent_revision: String,
                      revision: String,
                      original_span_digest: String,
                      replacement_digest: String,
                      reason: &str| TranscriptRewriteCommit {
            rewrite_generation: 0,
            parent_revision,
            revision,
            selection: TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
            original_span_digest,
            replacement_digest,
            messages_before: 1,
            messages_after: 1,
            reason: TranscriptRewriteReason::new(reason),
            actor: Some("released-fixture".to_string()),
            committed_at: SystemTime::UNIX_EPOCH,
        };
        let collapsed_commit = commit(
            parent_revision.clone(),
            collapsed_revision.clone(),
            parent_revision,
            collapsed_revision.clone(),
            "released spelling-only rewrite",
        );
        let mut commits = vec![collapsed_commit];
        if retain_semantic_tail {
            commits.push(commit(
                collapsed_revision.clone(),
                final_revision.clone(),
                collapsed_revision,
                final_revision.clone(),
                "released semantic rewrite",
            ));
        }

        let mut session = Session::new();
        session.push(final_message.clone());
        let id = session.id().clone();
        let transaction = connection
            .transaction()
            .expect("released collapse transaction");
        let root = TranscriptStrandId::root();
        insert_exact_released_strand_row(
            &transaction,
            &id,
            &root,
            &released_tool_row(&parent, canonical_raw, released_raw),
        );
        let mut parent_strand = root;
        let mut head_strand = parent_strand.clone();
        for (index, rewrite) in commits.iter().enumerate() {
            let child = TranscriptStrandId::from_rewrite(rewrite);
            let (message, physical_raw) = if index == 0 {
                (&collapsed, canonical_raw)
            } else {
                (&final_message, released_raw)
            };
            insert_exact_released_strand_row(
                &transaction,
                &id,
                &child,
                &released_tool_row(message, canonical_raw, physical_raw),
            );
            let mut commit_json =
                serde_json::to_value(rewrite).expect("serialize released collapse commit");
            commit_json
                .as_object_mut()
                .expect("released collapse commit object")
                .remove("rewrite_generation");
            transaction
                .execute(
                    "INSERT INTO session_rewrites (
                         session_id, rewrite_idx, parent_strand, parent_len,
                         strand, strand_len, commit_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 1, ?4, 1, ?5, ?6)",
                    params![
                        id.to_string(),
                        i64::try_from(index).expect("released collapse rewrite index"),
                        parent_strand.as_str(),
                        child.as_str(),
                        serde_json::to_vec(&commit_json)
                            .expect("serialize released collapse commit bytes"),
                        now_millis(),
                    ],
                )
                .expect("insert released collapse rewrite row");
            supersede_strand_in_txn(&transaction, &id, &parent_strand, &child)
                .expect("install released collapse supersession");
            parent_strand = child.clone();
            head_strand = child;
        }

        let head = SessionHead::from_session(&session, head_strand, 0)
            .expect("project released collapse head envelope");
        let mut head_json = serde_json::to_value(&head).expect("serialize released collapse head");
        let head_object = head_json
            .as_object_mut()
            .expect("released collapse head object");
        head_object.insert("version".to_string(), serde_json::json!(2));
        head_object.insert(
            "head_revision".to_string(),
            serde_json::Value::String(final_revision.clone()),
        );
        head_object.insert(
            "rewrite_count".to_string(),
            serde_json::json!(commits.len()),
        );
        for current_only in [
            "message_row_prefix",
            "row_lineage_anchor",
            "rewrite_prefix",
            "graph_prefix",
            "realtime_event_prefix",
            "metadata_identity",
        ] {
            head_object.remove(current_only);
        }
        let released_head: SessionHead =
            serde_json::from_value(head_json).expect("decode exact released collapse head");
        let released_head_bytes =
            serde_json::to_vec(&released_head).expect("serialize exact released collapse head");
        let released_token = format!("head-sha256:{:x}", Sha256::digest(&released_head_bytes));
        transaction
            .execute(
                "INSERT INTO session_heads (
                     session_id, version, strand, head_revision, message_count,
                     rewrite_count, total_tokens, created_at_ms, updated_at_ms,
                     metadata_json, head_json, cas_token
                 ) VALUES (?1, 2, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id.to_string(),
                    released_head.strand.as_str(),
                    released_head.head_revision,
                    i64::try_from(released_head.rewrite_count)
                        .expect("released collapse rewrite count"),
                    i64::try_from(released_head.usage.total_tokens())
                        .expect("released collapse token count"),
                    system_time_millis(released_head.created_at),
                    system_time_millis(released_head.updated_at),
                    serde_json::to_string(&released_head.metadata)
                        .expect("released collapse metadata"),
                    released_head_bytes,
                    released_token,
                ],
            )
            .expect("write exact released collapse head");
        transaction
            .commit()
            .expect("commit released collapse fixture");
        (id, final_revision)
    }

    fn insert_released_pending_rewrite_tail(
        connection: &mut Connection,
        head: &SessionHead,
        session: &Session,
    ) -> TranscriptRewriteCommit {
        let mut child_messages = session.messages().to_vec();
        let start = child_messages
            .len()
            .checked_sub(1)
            .expect("released pending fixture has a parent row");
        child_messages[start] = user("unadopted pending replacement");
        let child_revision =
            transcript_messages_digest(&child_messages).expect("released pending child digest");
        let commit = TranscriptRewriteCommit {
            rewrite_generation: 0,
            parent_revision: head.head_revision.clone(),
            revision: child_revision,
            selection: TranscriptRewriteSelection::MessageRange {
                start,
                end: start + 1,
            },
            original_span_digest: transcript_messages_digest(&session.messages()[start..=start])
                .expect("released pending original span"),
            replacement_digest: transcript_messages_digest(&child_messages[start..=start])
                .expect("released pending replacement span"),
            messages_before: session.messages().len(),
            messages_after: child_messages.len(),
            reason: TranscriptRewriteReason::new("unadopted pending rewrite"),
            actor: Some("released-fixture".to_string()),
            committed_at: SystemTime::UNIX_EPOCH,
        };
        let child_strand = TranscriptStrandId::from_rewrite(&commit);
        let transaction = connection
            .transaction()
            .expect("released pending transaction");
        insert_strand_rows_in_txn(
            &transaction,
            session.id(),
            &child_strand,
            0,
            &child_messages,
        )
        .expect("insert released pending child body");
        let mut commit_json =
            serde_json::to_value(&commit).expect("serialize released pending commit");
        commit_json
            .as_object_mut()
            .expect("released pending commit object")
            .remove("rewrite_generation");
        transaction
            .execute(
                "INSERT INTO session_rewrites (
                     session_id, rewrite_idx, parent_strand, parent_len,
                     strand, strand_len, commit_json, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    session.id().to_string(),
                    i64::try_from(head.rewrite_count).expect("released pending rewrite index"),
                    head.strand.as_str(),
                    i64::try_from(session.messages().len())
                        .expect("released pending parent length"),
                    child_strand.as_str(),
                    i64::try_from(child_messages.len()).expect("released pending child length"),
                    serde_json::to_vec(&commit_json)
                        .expect("serialize released pending commit bytes"),
                    now_millis(),
                ],
            )
            .expect("insert released pending rewrite row");
        transaction
            .commit()
            .expect("commit released pending rewrite fixture");
        commit
    }

    #[tokio::test]
    async fn released_rewrite_head_import_preserves_audit_and_supports_new_work() {
        let directory = TempDir::new().expect("released rewrite fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let released_session = imported_released_exact_splice_session();
        let released_head = insert_released_rewrite_head(&mut connection, &released_session);
        assert_eq!(released_head.rewrite_count, 2);
        drop(connection);

        let store =
            SqliteSessionStore::open(&path).expect("migrate exact released rewrite-bearing store");
        let imported = store
            .load(released_session.id())
            .await
            .expect("load migrated rewrite-bearing session")
            .expect("migrated rewrite-bearing session exists");
        assert_eq!(imported.messages(), released_session.messages());
        let incremental = incremental(&store);
        let imported_records = incremental
            .load_rewrites(released_session.id())
            .await
            .expect("load imported rewrite audit");
        assert_eq!(imported_records.len(), 2);
        let released_history = released_session
            .validated_transcript_history_state()
            .expect("released expected history validates")
            .expect("released expected history exists");
        let released_suffix = released_history
            .prove_commit_suffix_after(&TranscriptRewritePrefixAccumulator::empty())
            .expect("released expected rewrite suffix");
        let first_released_commit = released_suffix
            .commits()
            .next()
            .expect("released expected first rewrite");
        let first_released_parent = released_history
            .materialize_rewrite_parent(first_released_commit)
            .expect("materialize released expected first parent");
        assert_eq!(
            imported_records[0].parent_body.messages,
            first_released_parent.messages
        );
        assert_eq!(
            imported_records[1].revision_body.messages,
            released_session.messages()
        );
        let imported_head = incremental
            .load_head(released_session.id())
            .await
            .expect("load imported head")
            .expect("imported head exists");
        assert_eq!(imported_head.rewrite_count, 2);
        assert_eq!(
            imported_head.version,
            meerkat_core::SESSION_ENVELOPE_BASELINE_VERSION
        );

        let store_for_activation =
            SqliteSessionStore::open(&path).expect("open activation store handle");
        let id = released_session.id().clone();
        let (runtime_head, _) = store_for_activation
            .in_write_txn(move |transaction| {
                ensure_head_canonical_for_runtime_in_txn(transaction, &id)?
                    .ok_or(SessionStoreError::NotFound(id))
            })
            .await
            .expect("activate imported rewrite-bearing head");
        let materialized = incremental
            .materialize_head(&runtime_head)
            .await
            .expect("materialize imported rewrite audit");
        let mut continued = materialized.session().as_ref().clone();
        continued.push(user("post-import append"));
        let append = PreparedHeadCanonicalMutation::prepare(&continued, Some(runtime_head.clone()))
            .expect("prepare post-import append");
        incremental
            .apply_prepared_head_canonical_mutation(&append)
            .await
            .expect("apply post-import append");
        append
            .acknowledge_physical_projection(&mut continued, append.successor_head_token())
            .expect("acknowledge post-import append");

        continued
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![user("post-import replacement")],
                TranscriptRewriteReason::new("post-import rewrite"),
                Some("migration-test".to_string()),
                None,
            )
            .expect("commit post-import rewrite");
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &continued,
            &runtime_head,
            append.successor_head().clone(),
        )
        .expect("prepare post-import rewrite");
        incremental
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("apply post-import rewrite");

        let final_records = incremental
            .load_rewrites(released_session.id())
            .await
            .expect("load extended rewrite audit");
        assert_eq!(final_records.len(), 3);
        assert_eq!(
            final_records[..2]
                .iter()
                .map(|record| record.commit.reason.clone())
                .collect::<Vec<_>>(),
            [
                TranscriptRewriteReason::new("released edit one"),
                TranscriptRewriteReason::new("released edit two"),
            ]
        );
        let final_session = store
            .load(released_session.id())
            .await
            .expect("load post-import rewritten session")
            .expect("post-import rewritten session exists");
        assert_eq!(final_session.messages(), continued.messages());
    }

    #[tokio::test]
    async fn released_twenty_six_prompt_rewrites_import_as_exact_prefix_and_continue() {
        const RELEASED_REWRITE_COUNT: usize = 26;

        let directory = TempDir::new().expect("released prompt-chain fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let (id, released_head) =
            insert_released_prompt_rewrite_chain(&mut connection, RELEASED_REWRITE_COUNT);
        assert_eq!(
            released_head.rewrite_count,
            u64::try_from(RELEASED_REWRITE_COUNT).expect("released rewrite count")
        );
        drop(connection);

        let store =
            SqliteSessionStore::open(&path).expect("migrate released 26-prompt-rewrite store");
        let incremental = incremental(&store);
        let imported = store
            .load(&id)
            .await
            .expect("load migrated prompt chain")
            .expect("migrated prompt chain exists");
        let imported_history = imported
            .validated_transcript_history_state()
            .expect("imported prompt graph validates")
            .expect("imported prompt graph exists");
        assert_eq!(imported_history.commit_count(), RELEASED_REWRITE_COUNT);
        let imported_edges = imported_history.edges().to_vec();
        let imported_records = incremental
            .load_rewrites(&id)
            .await
            .expect("load all imported prompt rewrites");
        assert_eq!(imported_records.len(), RELEASED_REWRITE_COUNT);
        assert_eq!(
            imported_records
                .iter()
                .map(|record| record.commit.rewrite_generation)
                .collect::<Vec<_>>(),
            (1..=u64::try_from(RELEASED_REWRITE_COUNT).expect("released rewrite count"))
                .collect::<Vec<_>>()
        );

        let activation_store =
            SqliteSessionStore::open(&path).expect("open prompt-chain activation store");
        let activation_id = id.clone();
        let (runtime_head, _) = activation_store
            .in_write_txn(move |transaction| {
                ensure_head_canonical_for_runtime_in_txn(transaction, &activation_id)?
                    .ok_or(SessionStoreError::NotFound(activation_id))
            })
            .await
            .expect("activate imported prompt chain");
        assert_eq!(
            incremental
                .load_rewrites(&id)
                .await
                .expect("bare resume leaves prompt history untouched")
                .len(),
            RELEASED_REWRITE_COUNT,
            "0.8.11 activation must not mint a resume-time prompt replacement"
        );

        let materialized = incremental
            .materialize_head(&runtime_head)
            .await
            .expect("materialize imported prompt chain");
        let mut continued = materialized.session().as_ref().clone();
        continued.push(Message::System(SystemMessage::new(
            "post-upgrade ordered instruction",
        )));
        let append = PreparedHeadCanonicalMutation::prepare(&continued, Some(runtime_head.clone()))
            .expect("prepare post-upgrade System append");
        incremental
            .apply_prepared_head_canonical_mutation(&append)
            .await
            .expect("persist post-upgrade System append");
        append
            .acknowledge_physical_projection(&mut continued, append.successor_head_token())
            .expect("acknowledge post-upgrade System append");
        assert_eq!(
            incremental
                .load_rewrites(&id)
                .await
                .expect("System append leaves rewrite history untouched")
                .len(),
            RELEASED_REWRITE_COUNT
        );

        continued
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::System(SystemMessage::new(
                    "first current prompt rewrite",
                ))],
                TranscriptRewriteReason::new("post-upgrade explicit rewrite"),
                Some("migration-test".to_string()),
                None,
            )
            .expect("commit first current prompt rewrite");
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &continued,
            &runtime_head,
            append.successor_head().clone(),
        )
        .expect("prepare first current prompt rewrite");
        incremental
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("persist first current prompt rewrite");

        let final_records = incremental
            .load_rewrites(&id)
            .await
            .expect("load extended prompt rewrite audit");
        assert_eq!(final_records.len(), RELEASED_REWRITE_COUNT + 1);
        assert_eq!(
            final_records[..RELEASED_REWRITE_COUNT]
                .iter()
                .map(|record| &record.commit)
                .collect::<Vec<_>>(),
            imported_records
                .iter()
                .map(|record| &record.commit)
                .collect::<Vec<_>>(),
            "all released prompt rewrites must remain the exact ordered prefix"
        );
        assert_eq!(
            final_records
                .last()
                .expect("current rewrite exists")
                .commit
                .rewrite_generation,
            u64::try_from(RELEASED_REWRITE_COUNT + 1).expect("current rewrite generation")
        );

        let final_session = store
            .load(&id)
            .await
            .expect("load continued prompt chain")
            .expect("continued prompt chain exists");
        let final_history = final_session
            .validated_transcript_history_state()
            .expect("continued prompt graph validates")
            .expect("continued prompt graph exists");
        assert_eq!(final_history.commit_count(), RELEASED_REWRITE_COUNT + 1);
        assert_eq!(
            &final_history.edges()[..RELEASED_REWRITE_COUNT],
            imported_edges.as_slice(),
            "current work must extend, never replace, the imported compact graph"
        );
    }

    #[tokio::test]
    async fn released_raw_spelling_collapse_rebuilds_only_semantic_rewrite_tail() {
        let directory = TempDir::new().expect("released collapse fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let (id, released_head_revision) = insert_released_raw_collapse_head(&mut connection, true);
        let exact_rows = connection
            .prepare(
                "SELECT message_json FROM session_strand_messages
                 WHERE session_id = ?1 ORDER BY strand, seq",
            )
            .expect("query released collapse rows")
            .query_map(params![id.to_string()], |row| {
                Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes())
            })
            .expect("read released collapse rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect released collapse rows");
        assert!(
            exact_rows.iter().any(|row| row
                .windows(br#"{"z":1,"a":2}"#.len())
                .any(|candidate| candidate == br#"{"z":1,"a":2}"#)),
            "fixture must retain the exact noncanonical released RawValue spelling"
        );
        drop(connection);

        let store =
            SqliteSessionStore::open(&path).expect("migrate released raw-spelling collapse");
        let incremental = incremental(&store);
        let head = incremental
            .load_head(&id)
            .await
            .expect("load rebuilt collapse head")
            .expect("rebuilt collapse head exists");
        assert_eq!(
            head.version,
            meerkat_core::SESSION_ENVELOPE_BASELINE_VERSION
        );
        assert_eq!(head.rewrite_count, 1);
        assert_ne!(head.head_revision, released_head_revision);
        let records = incremental
            .load_rewrites(&id)
            .await
            .expect("load rebuilt semantic rewrite tail");
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].commit.reason,
            TranscriptRewriteReason::new("released semantic rewrite")
        );

        let store_for_activation =
            SqliteSessionStore::open(&path).expect("open collapse activation store");
        let activation_id = id.clone();
        let (runtime_head, _) = store_for_activation
            .in_write_txn(move |transaction| {
                ensure_head_canonical_for_runtime_in_txn(transaction, &activation_id)?
                    .ok_or(SessionStoreError::NotFound(activation_id))
            })
            .await
            .expect("activate rebuilt collapse head");
        let materialized = incremental
            .materialize_head(&runtime_head)
            .await
            .expect("materialize rebuilt collapse head");
        let mut continued = materialized.session().as_ref().clone();
        continued
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![user("post-collapse replacement")],
                TranscriptRewriteReason::new("post-collapse rewrite"),
                Some("migration-test".to_string()),
                None,
            )
            .expect("commit post-collapse rewrite");
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &continued,
            &runtime_head,
            runtime_head.clone(),
        )
        .expect("prepare post-collapse rewrite");
        incremental
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("persist post-collapse rewrite");
        assert_eq!(
            incremental
                .load_rewrites(&id)
                .await
                .expect("load extended collapse history")
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn released_all_collapsed_raw_spelling_history_disappears_cleanly() {
        let directory = TempDir::new().expect("released all-collapsed fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let (id, released_head_revision) =
            insert_released_raw_collapse_head(&mut connection, false);
        drop(connection);

        let store =
            SqliteSessionStore::open(&path).expect("migrate all-collapsed released history");
        let incremental = incremental(&store);
        let head = incremental
            .load_head(&id)
            .await
            .expect("load all-collapsed rebuilt head")
            .expect("all-collapsed rebuilt head exists");
        assert_eq!(head.rewrite_count, 0);
        assert_eq!(head.head_revision, released_head_revision);
        assert!(
            incremental
                .load_rewrites(&id)
                .await
                .expect("load all-collapsed rewrite audit")
                .is_empty()
        );

        let store_for_activation =
            SqliteSessionStore::open(&path).expect("open all-collapsed activation store");
        let activation_id = id.clone();
        let (runtime_head, _) = store_for_activation
            .in_write_txn(move |transaction| {
                ensure_head_canonical_for_runtime_in_txn(transaction, &activation_id)?
                    .ok_or(SessionStoreError::NotFound(activation_id))
            })
            .await
            .expect("activate all-collapsed rebuilt head");
        let materialized = incremental
            .materialize_head(&runtime_head)
            .await
            .expect("materialize all-collapsed rebuilt head");
        let mut continued = materialized.session().as_ref().clone();
        continued
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![user("first current rewrite")],
                TranscriptRewriteReason::new("current rewrite"),
                Some("migration-test".to_string()),
                None,
            )
            .expect("commit first current rewrite");
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &continued,
            &runtime_head,
            runtime_head.clone(),
        )
        .expect("prepare first current rewrite");
        incremental
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("persist first current rewrite");
        assert_eq!(
            incremental
                .load_rewrites(&id)
                .await
                .expect("load first current rewrite")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn released_unadopted_pending_rewrite_is_discarded_before_current_work() {
        let directory = TempDir::new().expect("released pending fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let released_session = imported_released_exact_splice_session();
        let released_head = insert_released_rewrite_head(&mut connection, &released_session);
        let pending = insert_released_pending_rewrite_tail(
            &mut connection,
            &released_head,
            &released_session,
        );
        assert_eq!(pending.rewrite_generation, 0);
        assert_eq!(
            rewrite_row_count_in_txn(
                &connection.transaction().expect("pending count transaction"),
                released_session.id()
            )
            .expect("count released pending rows"),
            released_head.rewrite_count + 1
        );
        drop(connection);

        let store =
            SqliteSessionStore::open(&path).expect("migrate released head with pending rewrite");
        let incremental = incremental(&store);
        let imported_head = incremental
            .load_head(released_session.id())
            .await
            .expect("load pending-cleaned head")
            .expect("pending-cleaned head exists");
        assert_eq!(imported_head.rewrite_count, 2);
        let imported_records = incremental
            .load_rewrites(released_session.id())
            .await
            .expect("load pending-cleaned audit");
        assert_eq!(imported_records.len(), 2);
        assert!(
            imported_records
                .iter()
                .all(|record| record.commit.reason != pending.reason),
            "the separately durable runtime candidate owns recovery; public session migration \
             must not adopt its unadopted rewrite row"
        );

        let store_for_activation =
            SqliteSessionStore::open(&path).expect("open pending activation store");
        let activation_id = released_session.id().clone();
        let (runtime_head, _) = store_for_activation
            .in_write_txn(move |transaction| {
                ensure_head_canonical_for_runtime_in_txn(transaction, &activation_id)?
                    .ok_or(SessionStoreError::NotFound(activation_id))
            })
            .await
            .expect("activate pending-cleaned head");
        let materialized = incremental
            .materialize_head(&runtime_head)
            .await
            .expect("materialize pending-cleaned head");
        let mut continued = materialized.session().as_ref().clone();
        continued
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![user("first post-pending rewrite")],
                TranscriptRewriteReason::new("post-pending rewrite"),
                Some("migration-test".to_string()),
                None,
            )
            .expect("commit first post-pending rewrite");
        let rewrite = PreparedHeadCanonicalRewriteMutation::prepare_intra_turn(
            &continued,
            &runtime_head,
            runtime_head.clone(),
        )
        .expect("prepare first post-pending rewrite");
        incremental
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("persist first post-pending rewrite");
        incremental
            .apply_prepared_head_canonical_rewrite_mutation(&rewrite)
            .await
            .expect("retry first post-pending rewrite idempotently");
        let records = incremental
            .load_rewrites(released_session.id())
            .await
            .expect("load post-pending audit");
        assert_eq!(records.len(), 3);
        assert_eq!(records[2].commit.rewrite_generation, 3);
        assert_eq!(
            records[2].commit.reason,
            TranscriptRewriteReason::new("post-pending rewrite")
        );
    }

    #[test]
    fn corrupt_released_pending_rewrite_rolls_back_entire_migration() {
        let directory = TempDir::new().expect("corrupt pending fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let released_session = imported_released_exact_splice_session();
        let released_head = insert_released_rewrite_head(&mut connection, &released_session);
        let mut pending = insert_released_pending_rewrite_tail(
            &mut connection,
            &released_head,
            &released_session,
        );
        pending.parent_revision = format!("sha256:{}", "0".repeat(64));
        let mut pending_json =
            serde_json::to_value(&pending).expect("serialize corrupt pending commit");
        pending_json
            .as_object_mut()
            .expect("corrupt pending commit object")
            .remove("rewrite_generation");
        connection
            .execute(
                "UPDATE session_rewrites
                 SET commit_json = ?1
                 WHERE session_id = ?2 AND rewrite_idx = ?3",
                params![
                    serde_json::to_vec(&pending_json)
                        .expect("serialize corrupt pending commit bytes"),
                    released_session.id().to_string(),
                    i64::try_from(released_head.rewrite_count)
                        .expect("corrupt pending rewrite index"),
                ],
            )
            .expect("corrupt pending rewrite row");
        let source_head: (Vec<u8>, String) = connection
            .query_row(
                "SELECT head_json, cas_token FROM session_heads WHERE session_id = ?1",
                params![released_session.id().to_string()],
                |row| Ok((row.get::<_, JsonColumnBytes>(0)?.into_bytes(), row.get(1)?)),
            )
            .expect("capture released head before failed migration");
        drop(connection);

        let error = SqliteSessionStore::open(&path)
            .err()
            .expect("corrupt released pending rewrite must fail migration");
        assert!(
            error.to_string().contains("unadopted successor"),
            "unexpected migration failure: {error}"
        );
        let connection = open_connection(&path).expect("reopen rolled-back pending fixture");
        assert_eq!(
            meerkat_sqlite::domain_version(&connection, SESSION_STORE_DOMAIN.name)
                .expect("read rolled-back schema version"),
            Some(2)
        );
        assert_eq!(
            connection
                .query_row(
                    "SELECT COUNT(*) FROM session_rewrites WHERE session_id = ?1",
                    params![released_session.id().to_string()],
                    |row| row.get::<_, i64>(0),
                )
                .expect("count rows after rollback"),
            3
        );
        let rolled_back_head: (Vec<u8>, String) = connection
            .query_row(
                "SELECT head_json, cas_token FROM session_heads WHERE session_id = ?1",
                params![released_session.id().to_string()],
                |row| Ok((row.get::<_, JsonColumnBytes>(0)?.into_bytes(), row.get(1)?)),
            )
            .expect("read released head after failed migration");
        assert_eq!(rolled_back_head, source_head);
    }

    #[derive(Debug, PartialEq, Eq)]
    struct ReleasedPhysicalSnapshot {
        schema_version: Option<i64>,
        head: (i64, Vec<u8>, String),
        strand_rows: Vec<(String, i64, Vec<u8>)>,
        rewrite_rows: Vec<(i64, String, i64, String, i64, Vec<u8>)>,
        links: Vec<(String, String, i64, i64, i64, i64)>,
    }

    fn released_physical_snapshot(
        connection: &Connection,
        id: &SessionId,
    ) -> ReleasedPhysicalSnapshot {
        let head = connection
            .query_row(
                "SELECT version, head_json, cas_token
                 FROM session_heads WHERE session_id = ?1",
                params![id.to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                        row.get(2)?,
                    ))
                },
            )
            .expect("snapshot released head");
        let strand_rows = connection
            .prepare(
                "SELECT strand, seq, message_json
                 FROM session_strand_messages
                 WHERE session_id = ?1
                 ORDER BY strand, seq",
            )
            .expect("prepare released strand snapshot")
            .query_map(params![id.to_string()], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get::<_, JsonColumnBytes>(2)?.into_bytes(),
                ))
            })
            .expect("read released strand snapshot")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect released strand snapshot");
        let rewrite_rows = connection
            .prepare(
                "SELECT rewrite_idx, parent_strand, parent_len, strand, strand_len, commit_json
                 FROM session_rewrites
                 WHERE session_id = ?1
                 ORDER BY rewrite_idx",
            )
            .expect("prepare released rewrite snapshot")
            .query_map(params![id.to_string()], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get::<_, JsonColumnBytes>(5)?.into_bytes(),
                ))
            })
            .expect("read released rewrite snapshot")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect released rewrite snapshot");
        let links = connection
            .prepare(
                "SELECT strand, successor, strand_len, splice_start, splice_end, successor_end
                 FROM session_strand_links
                 WHERE session_id = ?1
                 ORDER BY strand",
            )
            .expect("prepare released link snapshot")
            .query_map(params![id.to_string()], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .expect("read released link snapshot")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect released link snapshot");
        ReleasedPhysicalSnapshot {
            schema_version: meerkat_sqlite::domain_version(connection, SESSION_STORE_DOMAIN.name)
                .expect("snapshot released schema version"),
            head,
            strand_rows,
            rewrite_rows,
            links,
        }
    }

    fn assert_released_digest_migration_rolls_back(
        connection: &mut Connection,
        id: &SessionId,
        expected_error: &str,
    ) {
        let source = released_physical_snapshot(connection, id);
        let error = meerkat_sqlite::apply_domain_migrations(connection, &SESSION_STORE_DOMAIN)
            .expect_err("tampered released digest evidence must fail migration");
        assert!(
            error.to_string().contains(expected_error),
            "unexpected migration error: {error}"
        );
        assert_eq!(
            released_physical_snapshot(connection, id),
            source,
            "digest refusal must roll back schema, head, rows, rewrites, and links"
        );
    }

    fn replace_released_row_bytes(
        connection: &Connection,
        id: &SessionId,
        strand: &str,
        seq: i64,
        needle: &[u8],
        replacement: &[u8],
    ) {
        let mut row = connection
            .query_row(
                "SELECT message_json
                 FROM session_strand_messages
                 WHERE session_id = ?1 AND strand = ?2 AND seq = ?3",
                params![id.to_string(), strand, seq],
                |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
            )
            .expect("read released row to tamper");
        assert_eq!(
            replace_all_bytes(&mut row, needle, replacement),
            1,
            "tamper fixture must replace exactly one byte span"
        );
        connection
            .execute(
                "UPDATE session_strand_messages
                 SET message_json = ?1
                 WHERE session_id = ?2 AND strand = ?3 AND seq = ?4",
                params![row, id.to_string(), strand, seq],
            )
            .expect("write tampered released row");
    }

    #[test]
    fn released_raw_semantic_live_row_tamper_rolls_back_every_physical_owner() {
        let directory = TempDir::new().expect("raw tamper fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let (id, _) = insert_released_raw_collapse_head(&mut connection, true);
        let head_strand: String = connection
            .query_row(
                "SELECT strand FROM session_heads WHERE session_id = ?1",
                params![id.to_string()],
                |row| row.get(0),
            )
            .expect("released live strand");
        replace_released_row_bytes(&connection, &id, &head_strand, 0, br#""z":1"#, br#""z":9"#);

        assert_released_digest_migration_rolls_back(
            &mut connection,
            &id,
            "live head digest mismatch",
        );
    }

    #[test]
    fn released_endpoint_label_body_mismatch_rolls_back_every_physical_owner() {
        let directory = TempDir::new().expect("endpoint tamper fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let released = imported_released_exact_splice_session();
        insert_released_rewrite_head(&mut connection, &released);
        let mut commit: serde_json::Value = connection
            .query_row(
                "SELECT commit_json
                 FROM session_rewrites
                 WHERE session_id = ?1 AND rewrite_idx = 0",
                params![released.id().to_string()],
                |row| {
                    let bytes = row.get::<_, JsonColumnBytes>(0)?.into_bytes();
                    Ok(serde_json::from_slice(&bytes).expect("decode released commit"))
                },
            )
            .expect("released first commit");
        commit["parent_revision"] = serde_json::json!(format!("sha256:{}", "0".repeat(64)));
        connection
            .execute(
                "UPDATE session_rewrites
                 SET commit_json = ?1
                 WHERE session_id = ?2 AND rewrite_idx = 0",
                params![
                    serde_json::to_vec(&commit).expect("serialize tampered endpoint label"),
                    released.id().to_string(),
                ],
            )
            .expect("tamper released endpoint label");

        assert_released_digest_migration_rolls_back(
            &mut connection,
            released.id(),
            "rewrite parent endpoint digest mismatch",
        );
    }

    #[test]
    fn released_non_raw_live_row_tamper_rolls_back_every_physical_owner() {
        let directory = TempDir::new().expect("ordinary tamper fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let (id, _) = insert_released_raw_collapse_head(&mut connection, true);
        let head_strand: String = connection
            .query_row(
                "SELECT strand FROM session_heads WHERE session_id = ?1",
                params![id.to_string()],
                |row| row.get(0),
            )
            .expect("released live strand");
        replace_released_row_bytes(
            &connection,
            &id,
            &head_strand,
            0,
            b"opaque-revised",
            b"opaque-tampered",
        );

        assert_released_digest_migration_rolls_back(
            &mut connection,
            &id,
            "live head digest mismatch",
        );
    }

    #[test]
    fn released_selected_span_label_tamper_rolls_back_every_physical_owner() {
        let directory = TempDir::new().expect("span tamper fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let mut connection = released_v2_file(&path);
        let released = imported_released_exact_splice_session();
        insert_released_rewrite_head(&mut connection, &released);
        let mut commit: serde_json::Value = connection
            .query_row(
                "SELECT commit_json
                 FROM session_rewrites
                 WHERE session_id = ?1 AND rewrite_idx = 0",
                params![released.id().to_string()],
                |row| {
                    let bytes = row.get::<_, JsonColumnBytes>(0)?.into_bytes();
                    Ok(serde_json::from_slice(&bytes).expect("decode released commit"))
                },
            )
            .expect("released first commit");
        commit["original_span_digest"] = serde_json::json!(format!("sha256:{}", "0".repeat(64)));
        connection
            .execute(
                "UPDATE session_rewrites
                 SET commit_json = ?1
                 WHERE session_id = ?2 AND rewrite_idx = 0",
                params![
                    serde_json::to_vec(&commit).expect("serialize tampered span label"),
                    released.id().to_string(),
                ],
            )
            .expect("tamper released span label");

        assert_released_digest_migration_rolls_back(
            &mut connection,
            released.id(),
            "rewrite original span digest mismatch",
        );
    }

    #[tokio::test]
    async fn released_blob_only_import_preserves_plain_save_and_head_conversion() {
        let directory = TempDir::new().expect("released blob fixture directory");
        let path = directory.path().join("sessions.sqlite3");
        let connection = released_v2_file(&path);
        let source = released_exact_splice_document();
        let released_session = insert_released_blob_row(&connection, &source);
        drop(connection);

        let store = SqliteSessionStore::open(&path).expect("migrate exact released blob-only row");
        let loaded = store
            .load(released_session.id())
            .await
            .expect("load migrated blob-only session")
            .expect("migrated blob-only session exists");
        assert_eq!(loaded.messages(), released_session.messages());
        assert_eq!(
            loaded
                .validated_transcript_history_state()
                .expect("migrated blob history validates")
                .expect("migrated blob retains history")
                .state()
                .commit_count(),
            2
        );
        let listed = store
            .list(SessionFilter::default())
            .await
            .expect("list migrated blob-only session");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, *released_session.id());
        let metadata = store
            .load_meta(released_session.id())
            .await
            .expect("load migrated blob metadata")
            .expect("migrated blob metadata exists");
        assert_eq!(metadata.id, *released_session.id());

        let mut plain_saved = loaded.clone();
        plain_saved.push(user("plain-save tail"));
        store
            .save(&plain_saved)
            .await
            .expect("plain-save migrated blob");
        let incremental = incremental(&store);
        assert!(
            incremental
                .load_canonical_head(released_session.id())
                .await
                .expect("probe blob-only canonical head")
                .is_none(),
            "plain save must keep the imported WholeBlob representation"
        );
        let synthesized = incremental
            .load_head(released_session.id())
            .await
            .expect("synthesize imported blob head")
            .expect("synthesized imported blob head exists");
        assert_eq!(synthesized.rewrite_count, 2);
        let synthesized_token =
            session_head_cas_token(&synthesized).expect("synthesized imported blob CAS");
        assert_eq!(
            session_head_cas_token(
                &incremental
                    .load_head(released_session.id())
                    .await
                    .expect("repeat synthesized head")
                    .expect("repeat synthesized head exists")
            )
            .expect("repeat synthesized CAS"),
            synthesized_token
        );

        let store_for_activation =
            SqliteSessionStore::open(&path).expect("open activation store handle");
        let id = released_session.id().clone();
        let (converted, converted_token) = store_for_activation
            .in_write_txn(move |transaction| {
                ensure_head_canonical_for_runtime_in_txn(transaction, &id)?
                    .ok_or(SessionStoreError::NotFound(id))
            })
            .await
            .expect("convert imported blob to current HeadCanonical");
        assert_eq!(
            session_head_cas_token(&converted).expect("converted canonical CAS"),
            converted_token
        );
        let materialized = incremental
            .materialize_head(&converted)
            .await
            .expect("materialize converted imported blob");
        assert_eq!(materialized.session().messages(), plain_saved.messages());
        assert_eq!(
            incremental
                .load_rewrites(released_session.id())
                .await
                .expect("load converted imported blob audit")
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn released_v0_8_10_rewrite_rows_backfill_exact_edges_without_relabeling_rows() {
        let (_dir, store) = temp_store();
        let session = imported_released_exact_splice_session();

        let history = session
            .validated_transcript_history_state()
            .unwrap()
            .expect("fixture carries validated compact history");
        let layout =
            strand_layout_for_history(&session, Some(&history)).expect("current compact layout");
        assert_eq!(layout.rewrites.len(), 2);
        assert!(matches!(
            &layout.rewrites[0].parent_transition,
            PreparedHeadCanonicalParentTransition::ExactAppend
        ));
        assert!(matches!(
            &layout.rewrites[1].parent_transition,
            PreparedHeadCanonicalParentTransition::ExactSplice(_)
        ));

        let mut released_source = TranscriptStrandId::root();
        let released_rows = layout
            .rewrites
            .iter()
            .map(|rewrite| {
                let parent_strand = match &rewrite.parent_transition {
                    PreparedHeadCanonicalParentTransition::ExactAppend => released_source.clone(),
                    PreparedHeadCanonicalParentTransition::ExactSplice(_) => {
                        TranscriptStrandId::rebase(&rewrite.commit.parent_revision)
                    }
                };
                let strand = TranscriptStrandId::from_rewrite(&rewrite.commit);
                released_source = strand.clone();
                let mut released_commit = rewrite.commit.clone();
                released_commit.rewrite_generation = 0;
                (
                    released_commit,
                    parent_strand,
                    u64::try_from(rewrite.commit.messages_before).unwrap(),
                    strand,
                    u64::try_from(rewrite.commit.messages_after).unwrap(),
                )
            })
            .collect::<Vec<_>>();
        let expected_count = u64::try_from(released_rows.len()).unwrap();
        let id = session.id().clone();
        store
            .in_write_txn(move |tx| {
                for (index, (commit, parent, parent_len, strand, strand_len)) in
                    released_rows.iter().enumerate()
                {
                    tx.execute(
                        "INSERT INTO session_rewrites
                             (session_id, rewrite_idx, parent_strand, parent_len, strand,
                              strand_len, commit_json, graph_edge_json, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8)",
                        params![
                            id.to_string(),
                            i64::try_from(index)
                                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                            parent.as_str(),
                            i64::try_from(*parent_len)
                                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                            strand.as_str(),
                            i64::try_from(*strand_len)
                                .map_err(|_| SessionStoreError::Corrupted(id.clone()))?,
                            serde_json::to_vec(commit).map_err(SessionStoreError::from)?,
                            now_millis(),
                        ],
                    )
                    .map_err(StoreError::from)
                    .map_err(into_session_store_error)?;
                }

                let expected_prefix = session
                    .transcript_rewrite_prefix_authority()
                    .ok_or_else(|| SessionStoreError::Corrupted(id.clone()))?;
                if expected_prefix.occurrence_count() != expected_count {
                    return Err(SessionStoreError::Corrupted(id));
                }
                backfill_rewrite_graph_edges_from_validated_session_in_txn(
                    tx,
                    &session,
                    &expected_prefix,
                )?;
                let stored = indexed_rewrite_rows_range_in_txn(tx, &id, 0, expected_count)?;
                assert_eq!(stored.len(), layout.rewrites.len());
                for ((_, row), (released, expected)) in stored
                    .iter()
                    .zip(released_rows.iter().zip(&layout.rewrites))
                {
                    assert_eq!(row.commit, expected.commit);
                    assert_eq!(row.parent_strand, released.1);
                    assert_eq!(row.strand, released.3);
                    assert_eq!(
                        row.graph_edge_json.as_deref(),
                        Some(expected.serialized_graph_edge.as_slice())
                    );
                    assert_ne!(
                        row.strand, expected.strand,
                        "released physical ids must not be confused with current occurrence ids"
                    );
                    if matches!(
                        &expected.parent_transition,
                        PreparedHeadCanonicalParentTransition::ExactSplice(_)
                    ) {
                        assert_ne!(
                            row.parent_strand, expected.parent_strand,
                            "released non-append parents use rebase ids, not current occurrence bridges"
                        );
                    }
                }
                Ok(())
            })
            .await
            .expect("released rows backfill without physical relabeling");
    }

    #[tokio::test]
    async fn legacy_head_canonical_rewrite_paths_fail_closed_without_replay_edges() {
        let (_dir, store) = temp_store();
        let inc = incremental(&store);
        let (parent, compacted, commit) = compacted_fixture();
        let head = seed_incremental(&inc, &parent).await;
        let token = session_head_cas_token(&head).unwrap();
        let record = record_for(&compacted, &commit);

        let error = inc
            .commit_rewrite(parent.id(), &record, SessionHeadCas::IfToken(token.clone()))
            .await
            .expect_err("record-only incremental rewrites cannot prove a replay edge");
        assert!(matches!(
            error,
            SessionStoreError::InvalidTranscriptRewrite { .. }
        ));
        let error = store
            .save_transcript_rewrite(&compacted, &commit)
            .await
            .expect_err("record-only compatibility save cannot prove a replay edge");
        assert!(matches!(
            error,
            SessionStoreError::InvalidTranscriptRewrite { .. }
        ));
        assert!(
            inc.load_rewrite_commits(parent.id())
                .await
                .unwrap()
                .is_empty()
        );

        // A released/preexisting record-only pending row cannot be smuggled
        // into current authority by calling save_head directly.
        let child = TranscriptStrandId::from_rewrite(&commit);
        let conn = open_connection(store.path()).unwrap();
        conn.execute(
            "INSERT INTO session_rewrites
                 (session_id, rewrite_idx, parent_strand, parent_len, strand,
                  strand_len, commit_json, graph_edge_json, created_at_ms)
             VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6, NULL, ?7)",
            params![
                parent.id().to_string(),
                TranscriptStrandId::root().as_str(),
                i64::try_from(commit.messages_before).unwrap(),
                child.as_str(),
                i64::try_from(commit.messages_after).unwrap(),
                serde_json::to_vec(&commit).unwrap(),
                now_millis(),
            ],
        )
        .unwrap();
        drop(conn);
        let unproved_head = SessionHead::from_session(&compacted, child, 1).unwrap();
        let error = inc
            .save_head(&unproved_head, SessionHeadCas::IfToken(token))
            .await
            .expect_err("save_head must not adopt a rewrite without an exact replay edge");
        assert!(matches!(
            error,
            SessionStoreError::InvalidTranscriptRewrite { .. }
        ));
        assert!(
            inc.load_rewrite_commits(parent.id())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(total_strand_rows(store.path(), parent.id()), 4);
    }

    #[tokio::test]
    async fn whole_blob_snapshot_read_view_is_side_effect_free_without_runtime_receipt() {
        let (_dir, store) = temp_store();

        // Supported whole-blob snapshot with two audited rewrites and a live
        // append tail. Activation must preserve both authorities: the graph
        // stays at the latest audited occurrence while the physical head
        // names the complete live transcript.
        let mut session = Session::new();
        session.push(user("turn one"));
        session.push(user("turn two"));
        store.save(&session).await.unwrap();
        let _first_commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                vec![user("[compacted] summary one")],
                TranscriptRewriteReason::new("compaction"),
                Some("test".to_string()),
                None,
            )
            .unwrap();
        session.push(user("turn three"));
        let second_commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                vec![user("[compacted] summary two")],
                TranscriptRewriteReason::new("compaction"),
                Some("test".to_string()),
                None,
            )
            .unwrap();
        let audited_graph = session
            .validated_transcript_history_state()
            .unwrap()
            .expect("second rewrite installs audited graph");
        let audited_rewrite_prefix = audited_graph.rewrite_prefix().clone();
        let audited_graph_prefix = audited_graph.graph_prefix().clone();
        session.push(user("turn four"));
        for turn in 0..16 {
            session.push(user(&format!("ordinary turn {turn}")));
        }
        let state = session
            .validated_transcript_history_state()
            .unwrap()
            .expect("ordinary appends retain typed compact history");
        assert_eq!(
            state.rewrite_prefix(),
            &audited_rewrite_prefix,
            "ordinary whole-blob appends must leave rewrite-prefix authority untouched"
        );
        assert_eq!(
            state.graph_prefix(),
            &audited_graph_prefix,
            "ordinary whole-blob appends must leave compact graph authority untouched"
        );
        assert_eq!(state.head(), second_commit.revision);
        assert_eq!(
            state.commits().next_back(),
            Some(&second_commit),
            "audited graph must end at the exact latest rewrite occurrence"
        );
        assert_ne!(
            state.head(),
            session.transcript_content_digest().unwrap(),
            "live tail authority must remain separate from the audited graph head"
        );

        // Seed the supported WholeBlob side of the activation boundary.
        store.save_authoritative_projection(&session).await.unwrap();
        assert!(blob_row_bytes(store.path(), session.id()).is_some());

        let inc = incremental(&store);
        // Blob-only exceptional reads may explicitly materialize occurrence
        // bodies, but they must not force migration or revive a k-fold strand
        // vector in the layout carrier.
        let blob_records = inc.load_rewrites(session.id()).await.unwrap();
        assert_eq!(blob_records.len(), 2);
        let first_parent = &blob_records[0].parent_body.messages;
        let blob_root = inc
            .load_messages(
                session.id(),
                &TranscriptStrandId::root(),
                0..u64::try_from(first_parent.len()).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(&blob_root, first_parent);

        // load_head synthesizes deterministically without writing.
        let synthesized = inc.load_head(session.id()).await.unwrap().unwrap();
        assert_eq!(synthesized.rewrite_count, 2);
        assert_eq!(synthesized.message_count, session.messages().len() as u64);
        let synthesized_token = session_head_cas_token(&synthesized).unwrap();
        let synthesized_again = inc.load_head(session.id()).await.unwrap().unwrap();
        assert_eq!(
            synthesized_again, synthesized,
            "the same stored WholeBlob must synthesize the same typed read view"
        );
        assert_eq!(
            session_head_cas_token(&synthesized_again).unwrap(),
            synthesized_token,
            "the synthesized view must deterministically bind its own CAS authority"
        );
        {
            let conn = open_connection(store.path()).unwrap();
            let heads: i64 = conn
                .query_row("SELECT COUNT(*) FROM session_heads", [], |row| row.get(0))
                .unwrap();
            assert_eq!(heads, 0, "load_head must not write");
        }
    }

    #[tokio::test]
    async fn empty_inline_head_loads_and_checks_the_first_row_before_decoding() {
        let (_dir, store) = temp_store();
        let inc = incremental(&store);
        let session = Session::new();
        let head = seed_incremental(&inc, &session).await;
        assert!(head.realtime_event_prefix.is_none());
        assert!(head_has_current_row_lineage_anchor(&head).unwrap());
        let mut loaded = store.load(&head.id).await.unwrap().unwrap();
        assert!(loaded.messages().is_empty());

        loaded.push(user("first"));
        store.save(&loaded).await.unwrap();
        let appended = inc.load_head(&head.id).await.unwrap().unwrap();
        assert!(appended.realtime_event_prefix.is_none());
        assert!(head_has_current_row_lineage_anchor(&appended).unwrap());
        assert_eq!(appended.message_count, 1);
        // A damaged physical row must fail the flat anchor check first,
        // even if the bytes could not decode as a Message either.
        let conn = open_connection(store.path()).unwrap();
        let changed = conn
            .execute(
                "UPDATE session_strand_messages SET message_json = X'7B7D'
                 WHERE session_id = ?1 AND strand = ?2 AND seq = 0",
                params![head.id.to_string(), appended.strand.as_str()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        drop(conn);
        assert!(matches!(
            store.load(&head.id).await,
            Err(SessionStoreError::TranscriptContinuityViolation { id, .. }) if id == head.id
        ));
    }

    #[tokio::test]
    async fn head_canonical_save_paths() {
        let (_dir, store) = temp_store();
        let inc = incremental(&store);
        let mut session = Session::new();
        session.push(user("one"));
        session.push(user("two"));
        seed_incremental(&inc, &session).await;
        let root = TranscriptStrandId::root();

        // Plain save append writes ONLY delta rows.
        let mut appended = store.load(session.id()).await.unwrap().unwrap();
        appended.push(user("three"));
        store.save(&appended).await.unwrap();
        assert_eq!(strand_row_count(store.path(), session.id(), &root), 3);

        // Plain save shrink is rejected.
        let mut shrunk = Session::with_id(session.id().clone());
        shrunk.push(user("one"));
        let err = store
            .save(&shrunk)
            .await
            .expect_err("head-canonical shrink must be rejected");
        assert!(matches!(
            err,
            SessionStoreError::MonotonicityViolation { .. }
        ));

        // Record-only rewrite saves are deliberately unsupported after
        // activation: only the prepared carrier proves exact replay edges.
        let mut compacted = store.load(session.id()).await.unwrap().unwrap();
        let parent_revision = compacted.transcript_revision().unwrap();
        let commit = compacted
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 3 },
                vec![user("[compacted] summary")],
                TranscriptRewriteReason::new("compaction"),
                Some("test".to_string()),
                Some(parent_revision),
            )
            .unwrap();
        let error = store
            .save_transcript_rewrite(&compacted, &commit)
            .await
            .expect_err("HeadCanonical compatibility rewrite must fail closed");
        assert!(matches!(
            error,
            SessionStoreError::InvalidTranscriptRewrite { .. }
        ));
        let head = inc.load_head(session.id()).await.unwrap().unwrap();
        assert_eq!(head.rewrite_count, 0);
        assert_eq!(head.message_count, 3);
        let slim = store.load(session.id()).await.unwrap().unwrap();
        assert_eq!(slim.messages().len(), 3);

        // save_authoritative_projection_if_current_revision with the
        // materialized token succeeds; a stale token is rejected.
        let current = store.load(session.id()).await.unwrap().unwrap();
        let token = meerkat_core::session_store::session_projection_cas_token(&current).unwrap();
        let mut next = current.clone();
        next.push(user("post-compaction turn"));
        store
            .save_authoritative_projection_if_current_revision(&next, Some(token.clone()))
            .await
            .expect("materialized token must match");
        let err = store
            .save_authoritative_projection_if_current_revision(&next, Some(token))
            .await
            .expect_err("stale token must be rejected");
        assert!(matches!(
            err,
            SessionStoreError::TranscriptContinuityViolation { .. }
        ));
    }

    /// A rebase strand switch (authoritative projection that does not extend
    /// the head strand) must supersede the strand it left instead of leaving
    /// a second full copy behind.
    #[tokio::test]
    async fn rebase_strand_switch_does_not_leave_a_second_transcript_copy() {
        let (_dir, store) = temp_store();
        let inc = incremental(&store);
        let mut seeded = Session::new();
        for turn in 0..5 {
            seeded.push(user(&format!("turn {turn}")));
        }
        seed_incremental(&inc, &seeded).await;
        assert_eq!(total_strand_rows(store.path(), seeded.id()), 5);

        // A projection that replaces message 0 does not extend the head
        // strand, so the write rebases onto a fresh strand.
        let mut projection = Session::with_id(seeded.id().clone());
        projection.push(user("refreshed turn 0"));
        for turn in 1..5 {
            projection.push(user(&format!("turn {turn}")));
        }
        store
            .save_authoritative_projection(&projection)
            .await
            .unwrap();

        let head = inc.load_head(seeded.id()).await.unwrap().unwrap();
        assert_ne!(head.strand, TranscriptStrandId::root());
        assert_eq!(
            total_strand_rows(store.path(), seeded.id()),
            5,
            "a rebase must not leave the abandoned strand's rows behind"
        );
        assert_eq!(
            strand_link_count(store.path(), seeded.id()),
            0,
            "an abandoned strand no rewrite names must be collected outright"
        );
        let slim = store.load(seeded.id()).await.unwrap().unwrap();
        assert_eq!(slim.messages(), projection.messages());
    }
}
