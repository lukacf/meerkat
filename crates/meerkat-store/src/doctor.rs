//! Read-only disk diagnosis behind `rkat storage doctor` (Phase 1 of the
//! storage unification arc).
//!
//! # Safety contract — safe against a live realm
//!
//! The first thing an operator does at 2 AM is run doctor against the wedged
//! production store, so this module:
//!
//! - never takes realm leases;
//! - never opens `Primary`-profile connections (those set pragmas and create
//!   files) — only [`meerkat_sqlite::ConnectionProfile::ReadOnly`] opens and
//!   raw `SELECT`s (the session-view queries grouped under one deferred read
//!   snapshot per database, so a live migration cannot hide a session
//!   between them);
//! - never creates database files or directories, and never changes logical
//!   database content; read-only SQLite opens may still create or update the
//!   `-wal`/`-shm` sidecars needed for a coherent live WAL read;
//! - never runs the schema ledger (versions are read with
//!   [`meerkat_sqlite::domain_version`], nothing is applied);
//! - reads **only** the roots named in the [`DiagnoseScope`] — no ambient
//!   root resolution.
//!
//! # Fault tolerance
//!
//! Per-realm-entry: one corrupt manifest or database yields a finding for
//! that entry and never aborts the sweep (contrast
//! `list_realm_manifests_in`, which fails the whole listing on one corrupt
//! manifest).
//!
//! # Storage census
//!
//! `census_storage_footprint` measures what each session actually costs on
//! disk — durable bytes against live-transcript bytes, the
//! `session_strand_messages` pool split into live prefixes and retained
//! copies (with `session_strand_links` supersessions counted so a
//! spliced-away strand still shows up as a retained revision), and the
//! frozen `sessions.session_json` archives behind head rows. Inline
//! WholeBlob graphs are measured through borrowed raw JSON: current compact
//! anchors and occurrence edges are reported separately from exact
//! released-0.8.10 full-body graphs, without typed body materialization.
//! Byte counts come from SQL `LENGTH(CAST(<column> AS BLOB))` over the
//! durable columns (byte-exact for TEXT-or-BLOB storage) or, for an inline
//! WholeBlob document, from the raw serialized JSON — never from a typed
//! re-serialization, which would report bytes the disk does not hold.
//!
//! The census is fail-closed: a row it cannot measure is counted, excluded
//! from every aggregate, and reported as
//! [`FINDING_STORAGE_CENSUS_UNMEASURED`]. It never reports an unmeasured
//! pool as healthy, and every message names the tables it measured so the
//! report cannot be read as covering a pool it never touched.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
#[cfg(test)]
use meerkat_core::SessionId;
use meerkat_core::session::TRANSCRIPT_HISTORY_FORMAT_CURRENT;
use meerkat_core::storage_diagnostics::{
    DatabaseInventory, DiagnoseScope, FindingSeverity, SqliteLockProfileReport,
    SqliteMemoryStatisticsSwitch, StorageDiagnosis, StorageDiagnosticsError, StorageFinding,
    StorageInventoryEntry, StorageMigrator,
};
use meerkat_core::{
    BlobId, ContentBlock, Message, REALM_MANIFEST_FILE_NAME, SESSION_TRANSCRIPT_HISTORY_STATE_KEY,
    Session, SessionMeta, SystemNoticeBlock, sanitize_realm_id,
    validate_current_persisted_transcript_history_slice,
};
use meerkat_sqlite::{
    JsonColumnBytes, MemoryStatisticsOutcome, SqliteLockProfile, SqliteLockProfileMismatch,
};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::Deserialize;

use crate::realm::{
    MANIFEST_LOCK_STALE_AFTER, REALM_LEASE_STALE_TTL_SECS, RealmLeaseRecord,
    SUPPORTED_MANIFEST_FORMAT,
};

// Stable kebab-case finding codes (shape-stable: never renamed).
/// Same realm id materialized under more than one swept root.
pub const FINDING_SPLIT_BRAIN_REALM: &str = "split-brain-realm";
/// A ledger domain version is newer than this binary supports.
pub const FINDING_SCHEMA_FROM_THE_FUTURE: &str = "schema-from-the-future";
/// A session references a blob object missing from the realm's blob store.
pub const FINDING_DANGLING_BLOB_REFERENCE: &str = "dangling-blob-reference";
/// A lease record older than the staleness window.
pub const FINDING_ORPHANED_LEASE: &str = "orphaned-lease";
/// A live lease record (the realm is in use).
pub const FINDING_ACTIVE_LEASE: &str = "active-lease";
/// A lease file that does not parse (blocks destructive prune).
pub const FINDING_UNPARSEABLE_LEASE: &str = "unparseable-lease";
/// An existing database file with no migration ledger. Current store opens
/// may refuse it when the domain already owns schema objects.
pub const FINDING_NO_SCHEMA_LEDGER: &str = "no-schema-ledger";
/// A `*.pre-<version>-<timestamp>` migration backup artifact.
pub const FINDING_BACKUP_ARTIFACT: &str = "backup-artifact";
/// A `*.mfence` maintenance-fence lock file (inventory; created by normal
/// per-operation guards), or its `*.mpresence` presence-lock sibling (created
/// by kept connections and by maintenance at every database it fences).
pub const FINDING_MAINTENANCE_FENCE_LOCK: &str = "maintenance-fence-lock";
/// A mob store's incarnation custody lock file under `mobs/`
/// (`<mob store>.incarnation-custody`; inventory). The process running the
/// mob holds it for its whole life; never remove it.
pub const FINDING_MOB_INCARNATION_CUSTODY_LOCK: &str = "mob-incarnation-custody-lock";
/// Session hosting lock files under `hosting/` (inventory; derived runtime
/// files held by the process hosting each session, never durable state).
pub const FINDING_SESSION_HOSTING_LOCKS: &str = "session-hosting-locks";
/// Delivery coordination files under `delivery/` (inventory; the cold-delivery
/// owner lock, a derived runtime file).
pub const FINDING_DELIVERY_COORDINATION_FILES: &str = "delivery-coordination-files";
/// A `.realm_manifest.lock` older than the 30s staleness window.
pub const FINDING_STALE_MANIFEST_LOCK: &str = "stale-manifest-lock";
/// A quarantined corrupt index (`*.corrupt-<timestamp>`).
pub const FINDING_QUARANTINED_INDEX: &str = "quarantined-index";
/// A realm manifest that cannot be read or parsed.
pub const FINDING_REALM_MANIFEST_UNREADABLE: &str = "realm-manifest-unreadable";
/// A database file that cannot be opened or queried read-only.
pub const FINDING_DATABASE_UNREADABLE: &str = "database-unreadable";
/// Persisted session/message projections that do not decode during the blob
/// sweep (error severity).
pub const FINDING_SESSION_DOCUMENT_UNDECODABLE: &str = "session-document-undecodable";
/// Internal doctor failure (the sweep task itself failed).
pub const FINDING_DOCTOR_INTERNAL: &str = "doctor-internal";
/// A realm manifest whose `manifest_format` is newer than this binary
/// understands. Normal startup refuses it typed; doctor reports it and does
/// not sweep the fixed disk layout a future format may have relocated.
pub const FINDING_MANIFEST_FROM_THE_FUTURE: &str = "manifest-from-the-future";
/// A realm pinned to an external storage provider; its storage is diagnosed
/// by that provider's migrator, never by the disk sweep.
pub const FINDING_EXTERNAL_PROVIDER_REALM: &str = "external-provider-realm";
/// A required storage path occupied by the wrong file type (directory,
/// FIFO, socket, broken symlink, ...): the artifact exists but must never
/// census as merely absent.
pub const FINDING_STORAGE_PATH_WRONG_TYPE: &str = "storage-path-wrong-type";
/// A ledger domain name outside this binary's domain registry
/// ([`KNOWN_LEDGER_DOMAINS`]) — likely stamped by a newer or foreign binary.
pub const FINDING_UNKNOWN_LEDGER_DOMAIN: &str = "unknown-ledger-domain";
/// A candidate realms root that exists but cannot be listed (permissions)
/// or is occupied by a non-directory: nothing under it was diagnosed, so a
/// clean report would be a lie.
pub const FINDING_STATE_ROOT_UNREADABLE: &str = "state-root-unreadable";
/// A cross-candidate first-start reservation marker
/// (`.realm-first-start.<sanitized>.lock`) in a candidate root. Recent
/// markers are normal first-start coordination; stale ones are crash
/// leftovers, removed by age-based takeover on the next first start.
pub const FINDING_FIRST_START_MARKER: &str = "first-start-marker";
/// A session whose durable storage is disproportionate to the live
/// transcript it serves (retained transcript history dominates the
/// document).
pub const FINDING_TRANSCRIPT_HISTORY_OVERSIZED: &str = "transcript-history-oversized";
/// The `session_strand_messages` pool, split into the live head-strand
/// prefixes and the retained non-live transcript copies. Reported even when
/// healthy: an unmeasured pool is how 74.9x inflation went unnoticed.
pub const FINDING_STRAND_DUPLICATION_RECLAIMABLE: &str = "strand-duplication-reclaimable";
/// `sessions.session_json` bytes retained for sessions that already have a
/// `session_heads` row (frozen archives the session store never reads).
pub const FINDING_FROZEN_BLOB_ARCHIVE_RECLAIMABLE: &str = "frozen-blob-archive-reclaimable";
/// Raw inline transcript-graph footprint: compact current anchor/occurrence
/// edges and exact released-0.8.10 full-body documents are reported as
/// physically distinct representations.
pub const FINDING_INLINE_TRANSCRIPT_GRAPH_FOOTPRINT: &str = "inline-transcript-graph-footprint";
/// Exact released-0.8.10 graphs were structurally measured but their
/// arbitrary-base full-body semantics are intentionally proved only by the
/// one-time persisted-session ingress/migration authority.
pub const FINDING_RELEASED_TRANSCRIPT_GRAPH_SEMANTIC_VERIFICATION_DEFERRED: &str =
    "released-transcript-graph-semantic-verification-deferred";
/// Authenticated per-key HeadCanonical metadata cells, immutable state
/// transitions, and the physical/runtime owner references that keep exact
/// states reachable.
pub const FINDING_HEAD_METADATA_SIDECAR: &str = "head-metadata-sidecar";
/// Sessions written at session envelope 5, which a release before 0.9.9
/// cannot read: their documents hold operator-instruction entries (or the
/// recorded instruction state), a rewrite record that moved an instruction
/// activation row to another offset, or a retired instruction activation
/// body. Such a release refuses them until a roll-forward: typed at the
/// envelope where it reads a store's head row first, and as malformed
/// instruction activation history where it decodes a whole document that
/// holds a retired body. An operator lists them before a rollback.
/// Informational. The census covers the realms whose documents are on disk:
/// SQLite realms (head rows and documents in `sessions.sqlite3`) and JSONL
/// realms (the WholeBlob documents of their runtime store,
/// `runtime.sqlite3`). A host-store realm keeps its documents in the host's
/// store, not on disk, so the disk sweep cannot list them.
pub const FINDING_OPERATOR_INSTRUCTION_ENVELOPE: &str = "operator-instruction-envelope";
/// Sessions whose stored transcript holds the session's own
/// operator-instruction entry row after a conversation row. The stored row
/// stays there even when a model request places it in the leading System
/// prefix. Core 0.9.19 does not move it: on resume it refuses that placement
/// if the target binding cannot carry the row after the conversation.
/// Informational, with separate current and provisional totals. Each group
/// counts all matches by recorded model and names the first fifty sessions
/// by id. The stored model name does not establish what the resume target's
/// binding supports, so this is not a count of refusals. The census covers the realms
/// whose documents are on disk, as
/// [`FINDING_OPERATOR_INSTRUCTION_ENVELOPE`] does: a SQLite realm's
/// head-canonical sessions by their committed boundary (or physical head in
/// a standalone store) and its head-less documents, and a JSONL realm's WholeBlob documents.
pub const FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION: &str =
    "operator-instruction-entry-after-conversation";
/// Mob journals that hold operator-instruction events (the records a mob
/// committed and the member targets its members' sessions recorded),
/// written at mob event schema
/// [`meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION`]. A release
/// before operator instructions refuses such a mob typed until a
/// roll-forward, and Core 0.9.7 and 0.9.8 stop restoring every mob of the
/// realm at such a journal: before a downgrade, an operator destroys each
/// listed mob or moves its database out of the mob root. Informational.
/// The census reads the per-mob databases on disk (`mobs/<name>.db`).
pub const FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS: &str = "operator-instruction-mob-events";
/// Mob journals whose operator instruction records are past what a release
/// before 0.9.15 serves: more than 64 records, or more than 1 MiB of Active
/// bodies, in the mob as a whole. Since 0.9.15 a mob's limits bound one
/// member's snapshot (the shared records plus the member's own), so a mob
/// holds a member-targeted record for each of any number of members. A
/// release before 0.9.15 bounds the mob as a whole and puts every record in
/// every member's snapshot. Its release build replays such a journal
/// without a refusal and then cannot serve the mob: every step that
/// validates the mob's recovered state is refused (every spawn, every flow
/// run), and past 64 records every member's delivery is refused by its
/// session and a member that needs a new session fails to build. Before a
/// downgrade an operator keeps each listed mob on 0.9.15 or later, resets
/// it, or destroys it. Informational, with the two totals. The census reads
/// the per-mob databases on disk (`mobs/<name>.db`).
pub const FINDING_OPERATOR_INSTRUCTION_MOB_TOTALS: &str = "operator-instruction-mob-totals";
/// A mob store's identity-store rows of schema version 2 and later: the rows
/// of store-owned identities (present, pending their host's preparation or
/// archived), the tombstones of removed names of either custody, and rows
/// this build cannot read. A release before 0.9.9 does not read them (Core
/// 0.9.8 reads each such identity as unreadable and refuses every new
/// identity-first adoption in the mob, and does not open a mob storage on a
/// host store that holds one), so a mob that holds any is downgraded to such
/// a release only through the downgrade cycle (an export, the purge of the
/// rows, and the import of the export after the roll-forward). A host's
/// downgrade tooling refuses while any remains. Informational, with the
/// counts only.
///
/// The rows are counted by the mob crate's reader
/// (`meerkat_mob::MobStorage::read_identity_record_rows`), which owns the
/// row rule and which this crate, below it in the crate graph, cannot call:
/// the disk sweep here never emits the finding. `rkat storage doctor` (built
/// with mob support) adds one per mob database (`mobs/<name>.db`) that holds
/// such rows, and Meta's storage doctor reports it for a Meta state
/// directory under the same code.
pub const FINDING_IDENTITY_STORE_ROWS: &str = "identity-store-rows";
/// Identity-store rows with a saved tool choice, and unreadable rows whose
/// choice is unknown. The CLI and Meta obtain both counts from the same
/// read-only mob store census as [`FINDING_IDENTITY_STORE_ROWS`].
pub const FINDING_IDENTITY_TOOL_CHOICES: &str = "identity-tool-choices";
/// Durable rows or documents the storage census could not measure. The
/// footprint findings exclude them, so the report says *unknown* instead of
/// implying the unmeasured bytes are healthy.
pub const FINDING_STORAGE_CENSUS_UNMEASURED: &str = "storage-census-unmeasured";
/// An existing JSONL session-index projection does not match the canonical
/// per-session JSONL files from which it is rebuildable.
pub const FINDING_JSONL_SESSION_INDEX_DIVERGED: &str = "jsonl-session-index-diverged";
/// The diagnosing process runs SQLite with at least one process-wide lock
/// ([`StorageDiagnosis::sqlite_lock_profile`] says which), so concurrent
/// connections in a process built the same way queue on it.
pub const FINDING_SQLITE_LOCK_PROFILE: &str = "sqlite-lock-profile";

/// Cap on individually reported dangling blob references per database; the
/// remainder is summarized in one finding so doctor stays usable on huge
/// realms.
const DANGLING_BLOB_REPORT_CAP: usize = 50;

/// Warn threshold for one session's durable bytes ÷ live transcript bytes.
///
/// A session that stores each live message once sits at ~1.0 (a small head
/// row plus one strand copy). Legitimate retention is bounded: one adopted
/// rewrite retains at most one extra full transcript (~2x), and a handful
/// of compactions add a few x more. The production regression this census
/// exists to catch ran at 63.8x for one identity and 74.9x fleet-wide
/// (worst session 118x), so 4.0 sits well above ordinary retention and far
/// below every observed defect value.
const TRANSCRIPT_HISTORY_RATIO_WARN: f64 = 4.0;

/// Floor under which no footprint finding is raised, whatever the ratio:
/// a small session's fixed head/metadata overhead can dwarf a two-message
/// transcript with nothing wrong, and there is no operator action worth
/// taking below a mebibyte of reclaimable bytes.
const STORAGE_CENSUS_RECLAIMABLE_FLOOR_BYTES: u64 = 1 << 20;

/// Warn threshold for the strand pool as a whole: at 2.0 the pool holds as
/// many retained bytes as live ones, i.e. duplication rather than
/// conversation has become the majority of the durable transcript store.
const STRAND_DUPLICATION_RATIO_WARN: f64 = 2.0;

/// Cap on individually reported oversized sessions per database; the
/// remainder is summarized (same discipline as
/// [`DANGLING_BLOB_REPORT_CAP`], lower because each line is verbose).
const TRANSCRIPT_HISTORY_REPORT_CAP: usize = 20;

/// Doctor's staleness horizon for first-start reservation markers: younger
/// markers are live coordination (info), older ones are crash leftovers
/// (warning). Deliberately far above the store's own takeover window so a
/// marker mid-takeover is never flagged.
const FIRST_START_MARKER_STALE_AFTER: Duration = Duration::from_mins(10);

const FIRST_START_MARKER_PREFIX: &str = ".realm-first-start.";
const FIRST_START_MARKER_SUFFIX: &str = ".lock";

/// Database files probed per realm directory, with the ledger domains their
/// owning stores stamp there. Shared with the Phase 6 migration framework
/// (`rkat storage migrate` reports the same file × domain matrix). Per-mob
/// databases (`mobs/<name>.db`, domain `mob`) are enumerated dynamically,
/// mirroring `enumerate_realm_sqlite_files` in `migrate.rs`.
pub const REALM_DATABASE_FILES: &[(&str, &[&str])] = &[
    (
        "sessions.sqlite3",
        &["session-store", "schedule-store", "runtime-store"],
    ),
    ("runtime.sqlite3", &["runtime-store"]),
    ("workgraph.sqlite3", &["workgraph"]),
    ("jobs.sqlite3", &["jobs"]),
    ("memory/memory.sqlite3", &["memory"]),
    ("tasks.db", &["tools-tasks"]),
    ("sessions_jsonl/session_index.sqlite3", &["jsonl-index"]),
    // Durable decisions beside `approvals.json` under the store path: the
    // realm root, or `sessions_jsonl/` on the JSONL backend. Created by the
    // first hold, so absent on realms that never held a decision.
    ("approval_decisions.sqlite3", &["approval-decisions"]),
    (
        "sessions_jsonl/approval_decisions.sqlite3",
        &["approval-decisions"],
    ),
];

/// Every ledger domain name a meerkat store stamps, across the whole crate
/// graph. Domains owned by crates above `meerkat-store` cannot have their
/// supported versions imported here without inverting the dependency order,
/// but their *names* are doctor vocabulary: a ledger row outside this
/// registry is reported as [`FINDING_UNKNOWN_LEDGER_DOMAIN`] instead of
/// being silently inventoried.
pub const KNOWN_LEDGER_DOMAINS: &[&str] = &[
    "session-store",
    "schedule-store",
    "runtime-store",
    // Lazily provisioned by the first durable-delivery write; absent on
    // realms that never used durable delivery, so it is deliberately NOT in
    // any `REALM_DATABASE_FILES` expected-domain list.
    "runtime-delivery",
    // Lazily provisioned by the first governed service call's audit append,
    // in the runtime store's file; absent on realms that never made one, so
    // it is not in any expected-domain list either.
    "runtime-service-call-audit",
    // Lazily provisioned by the first scoped tool grant write, in the
    // runtime store's file; absent on realms that never wrote a grant, so
    // it is not in any expected-domain list either.
    "runtime-tool-grants",
    "workgraph",
    // The WorkGraph attention weighing ledger, in the WorkGraph store's
    // file. Provisioned only by the start of a host that opted in to it
    // (`[tools] workgraph_attention_ledger_enabled`); absent on every other
    // realm, so it is not in any expected-domain list either. Its tables
    // (the records, the head, the items older than the ledger, the
    // reconciliation receipts) are all of this one domain.
    "workgraph-attention-weighing",
    // Lazily provisioned by the first wait on a work item, in the WorkGraph
    // store's file; absent on stores that never opened a wait, so it is not
    // in any expected-domain list either.
    "workgraph-waits",
    // Lazily provisioned by the first work order step that reaches the
    // WorkGraph store, in that store's file, whether or not the step then
    // commits; absent on realms where no order step ever reached the store,
    // so it is not in any expected-domain list either.
    "workgraph-orders",
    // Grouped disposition receipts are created only on the first grouped write.
    "workgraph-dispositions",
    // Lazily provisioned by the first step of the responsibility register
    // that reaches the WorkGraph store, in that store's file; absent on
    // realms where no register step ever reached the store, so it is not
    // in any expected-domain list either.
    "workgraph-register",
    // Independent lazy domains for revision citations and host enrollment.
    // An enrolled gateway can have a writer before its first register step.
    "workgraph-register-bindings",
    "workgraph-register-writer",
    "jobs",
    "memory",
    "mob",
    "tools-tasks",
    "jsonl-index",
    "approval-decisions",
];

// The supported-version registry is shared with the migration framework:
// one authority for "which domains this binary can judge, and up to what
// version" (see `migrate::supported_domain_version`).
use crate::migrate::supported_domain_version;

/// Read-only diagnosis over exactly the roots in `scope` (see the module
/// docs for the safety contract).
pub async fn diagnose_disk_roots(scope: &DiagnoseScope) -> StorageDiagnosis {
    let scope = scope.clone();
    match tokio::task::spawn_blocking(move || diagnose_blocking(&scope)).await {
        Ok(diagnosis) => diagnosis,
        Err(join_error) => {
            let mut diagnosis = StorageDiagnosis::default();
            diagnosis.findings.push(StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DOCTOR_INTERNAL,
                format!("diagnosis sweep task failed: {join_error}"),
            ));
            diagnosis
        }
    }
}

/// The disk implementation of the [`StorageMigrator`] diagnose seam.
///
/// Deliberately a dumb unit struct delegating to [`diagnose_disk_roots`]:
/// the Phase 4 `RealmStorageProvider` returns it from `migrator()`. It adds
/// what no root holds: the SQLite lock profile of this process, whose
/// SQLite the disk stores run on.
#[derive(Debug, Clone, Copy, Default)]
pub struct DiskStorageMigrator;

#[async_trait]
impl StorageMigrator for DiskStorageMigrator {
    async fn diagnose(
        &self,
        scope: &DiagnoseScope,
    ) -> Result<StorageDiagnosis, StorageDiagnosticsError> {
        let mut diagnosis = diagnose_disk_roots(scope).await;
        record_sqlite_lock_profile(
            &mut diagnosis,
            SqliteLockProfile::effective(),
            meerkat_sqlite::memory_statistics_outcome(),
        );
        Ok(diagnosis)
    }
}

/// Report `effective` (with what the allocator-statistics switch found), and
/// warn with the build setting that fixes it when it is not the required
/// profile.
fn record_sqlite_lock_profile(
    diagnosis: &mut StorageDiagnosis,
    effective: SqliteLockProfile,
    switch: Option<MemoryStatisticsOutcome>,
) {
    let mut report = SqliteLockProfileReport::new(
        effective.memory_statistics,
        effective.shared_page_cache,
        effective.page_cache_overflow_statistics,
    );
    if let Some(switch) = switch {
        report = report.with_memory_statistics_switch(match switch {
            MemoryStatisticsOutcome::Applied => SqliteMemoryStatisticsSwitch::Applied,
            MemoryStatisticsOutcome::AlreadyOff => SqliteMemoryStatisticsSwitch::AlreadyOff,
            MemoryStatisticsOutcome::TooLate => SqliteMemoryStatisticsSwitch::TooLate,
        });
    }
    diagnosis.sqlite_lock_profile = Some(report);
    if !effective.is_required() {
        diagnosis.findings.push(StorageFinding::new(
            FindingSeverity::Warning,
            FINDING_SQLITE_LOCK_PROFILE,
            SqliteLockProfileMismatch { effective }.to_string(),
        ));
    }
}

fn diagnose_blocking(scope: &DiagnoseScope) -> StorageDiagnosis {
    let mut diagnosis = StorageDiagnosis::default();

    // Dedup candidate roots by canonical identity while preserving order, so
    // two spellings of one directory neither double-report nor fabricate a
    // split-brain twin.
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen_roots: Vec<PathBuf> = Vec::new();
    for root in &scope.state_roots {
        let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if seen_roots.contains(&canonical) {
            continue;
        }
        seen_roots.push(canonical);
        roots.push(root.clone());
    }

    // realm id -> (display dir, canonical dir) per materialization.
    let mut twin_map: BTreeMap<String, Vec<(PathBuf, PathBuf)>> = BTreeMap::new();

    for root in &roots {
        sweep_root(root, scope.realm.as_deref(), &mut diagnosis, &mut twin_map);
    }

    for (realm, locations) in &twin_map {
        let mut distinct: Vec<&(PathBuf, PathBuf)> = Vec::new();
        for location in locations {
            if !distinct.iter().any(|(_, canon)| canon == &location.1) {
                distinct.push(location);
            }
        }
        if distinct.len() > 1 {
            let paths = distinct
                .iter()
                .map(|(display, _)| display.display().to_string())
                .collect::<Vec<_>>()
                .join(" and ");
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_SPLIT_BRAIN_REALM,
                    format!(
                        "realm '{realm}' is materialized under multiple state roots: {paths}; \
                         reconcile with `rkat storage migrate` (Phase 6) before writing through \
                         either copy"
                    ),
                )
                .with_path(distinct[0].0.clone())
                .with_realm(realm.clone()),
            );
        }
    }

    diagnosis
}

/// Doctor's lenient typed view of a persisted realm manifest.
///
/// Deliberately parsed doctor-side instead of through the store's
/// fail-closed pin parse (`realm::parse_manifest_pin_bytes`): that parse
/// refuses future formats, external pins (in the disk composition), and
/// backends this build's features exclude — all states doctor must *report*
/// without aborting. The format ceiling is still judged against the one
/// authoritative [`SUPPORTED_MANIFEST_FORMAT`].
#[derive(Debug, Deserialize)]
struct ManifestSummary {
    realm_id: String,
    backend: String,
    /// Format 1 predates the field and is never serialized (mirrors
    /// `realm::default_manifest_format`).
    #[serde(default = "manifest_format_v1")]
    manifest_format: u32,
    /// External storage-provider pin; pre-field manifests carry it only in
    /// the `external:<name>` backend string.
    #[serde(default)]
    provider: Option<String>,
}

fn manifest_format_v1() -> u32 {
    1
}

impl ManifestSummary {
    /// Explicit `provider` field, with the `external:<name>` backend-string
    /// fallback older external pins used (mirrors `realm.rs`).
    fn provider_name(&self) -> Option<&str> {
        self.provider
            .as_deref()
            .or_else(|| self.backend.strip_prefix("external:"))
    }
}

/// Why a manifest could not be read into a [`ManifestSummary`].
enum ManifestFault {
    /// Unreadable or unparseable content
    /// ([`FINDING_REALM_MANIFEST_UNREADABLE`]).
    Unreadable(String),
    /// The manifest path is occupied by the wrong file type
    /// ([`FINDING_STORAGE_PATH_WRONG_TYPE`]).
    WrongType(String),
}

fn read_manifest_summary(path: &Path) -> Result<ManifestSummary, String> {
    let bytes = std::fs::read(path).map_err(|err| format!("manifest unreadable: {err}"))?;
    serde_json::from_slice(&bytes).map_err(|err| format!("manifest does not parse: {err}"))
}

/// What actually occupies a required storage path. `is_file()` alone folds
/// a directory, FIFO, broken symlink, or failing metadata probe into
/// "absent" and lets a damaged realm produce a clean report; doctor keeps
/// the three states distinct.
enum PathProbe {
    Absent,
    File,
    /// Path exists but is not a regular file (description of what it is).
    WrongType(&'static str),
    /// Metadata probe failed for a reason other than absence.
    Unreadable(std::io::Error),
}

fn probe_required_file(path: &Path) -> PathProbe {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return PathProbe::Absent,
        Err(err) => return PathProbe::Unreadable(err),
    };
    if metadata.file_type().is_symlink() {
        // Follow the link: a symlink to a regular file is a valid layout.
        return match std::fs::metadata(path) {
            Ok(target) if target.is_file() => PathProbe::File,
            Ok(target) if target.is_dir() => PathProbe::WrongType("a symlink to a directory"),
            Ok(_) => PathProbe::WrongType("a symlink to a non-regular file"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                PathProbe::WrongType("a broken symlink")
            }
            Err(err) => PathProbe::Unreadable(err),
        };
    }
    if metadata.is_file() {
        PathProbe::File
    } else if metadata.is_dir() {
        PathProbe::WrongType("a directory")
    } else {
        PathProbe::WrongType("a non-regular file (fifo/socket/device)")
    }
}

fn sweep_root(
    root: &Path,
    realm_filter: Option<&str>,
    diagnosis: &mut StorageDiagnosis,
    twin_map: &mut BTreeMap<String, Vec<(PathBuf, PathBuf)>>,
) {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        // An absent candidate root is a normal state, not a finding.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        // An unreadable or wrong-typed root must never fold into a clean
        // report: nothing under it was diagnosed.
        Err(err) => {
            let (code, message) = match std::fs::metadata(root) {
                Ok(metadata) if !metadata.is_dir() => (
                    FINDING_STORAGE_PATH_WRONG_TYPE,
                    format!("realms root is not a directory: {err}"),
                ),
                _ => (
                    FINDING_STATE_ROOT_UNREADABLE,
                    format!("cannot list realms root: {err}"),
                ),
            };
            diagnosis.findings.push(
                StorageFinding::new(FindingSeverity::Error, code, message)
                    .with_path(root.to_path_buf()),
            );
            return;
        }
    };
    let mut realm_dirs: Vec<PathBuf> = Vec::new();
    let mut first_start_markers: Vec<PathBuf> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            realm_dirs.push(path);
        } else if first_start_marker_slug(&path).is_some() {
            first_start_markers.push(path);
        }
    }
    realm_dirs.sort();
    first_start_markers.sort();
    sweep_first_start_markers(&first_start_markers, realm_filter, diagnosis);

    for dir in realm_dirs {
        let dir_name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if crate::migrate::is_backup_artifact_name(&dir_name) {
            // An archived realm copy under the registered backup naming
            // (`rkat storage migrate` split-brain resolution). It still
            // carries a manifest, but it is a frozen artifact, not a live
            // realm — treating it as one would resurrect the split-brain
            // finding forever. `rkat storage prune` owns its lifecycle.
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_BACKUP_ARTIFACT,
                    "archived realm directory (`*.pre-<version>-<timestamp>` backup artifact); \
                     lifecycle owned by `rkat storage prune`",
                )
                .with_path(dir.clone()),
            );
            continue;
        }
        let manifest_path = dir.join(REALM_MANIFEST_FILE_NAME);
        let manifest: Result<ManifestSummary, ManifestFault> =
            match probe_required_file(&manifest_path) {
                // No manifest at all: not a materialized realm directory.
                PathProbe::Absent => continue,
                PathProbe::File => {
                    read_manifest_summary(&manifest_path).map_err(ManifestFault::Unreadable)
                }
                PathProbe::WrongType(kind) => Err(ManifestFault::WrongType(format!(
                    "manifest path is {kind}, not a regular file"
                ))),
                PathProbe::Unreadable(err) => Err(ManifestFault::Unreadable(format!(
                    "manifest metadata unreadable: {err}"
                ))),
            };
        let (realm_label, backend) = match &manifest {
            Ok(summary) => (summary.realm_id.clone(), Some(summary.backend.clone())),
            Err(_) => (dir_name.clone(), None),
        };
        if let Some(filter) = realm_filter {
            let matches_dir = dir_name == sanitize_realm_id(filter);
            let matches_identity = realm_label == filter;
            if !matches_dir && !matches_identity {
                continue;
            }
        }
        match &manifest {
            Err(ManifestFault::Unreadable(detail)) => {
                diagnosis.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Error,
                        FINDING_REALM_MANIFEST_UNREADABLE,
                        detail.clone(),
                    )
                    .with_path(manifest_path.clone())
                    .with_realm(realm_label.clone()),
                );
            }
            Err(ManifestFault::WrongType(detail)) => {
                diagnosis.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Error,
                        FINDING_STORAGE_PATH_WRONG_TYPE,
                        detail.clone(),
                    )
                    .with_path(manifest_path.clone())
                    .with_realm(realm_label.clone()),
                );
            }
            Ok(_) => {}
        }
        let canonical_dir = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        twin_map
            .entry(realm_label.clone())
            .or_default()
            .push((dir.clone(), canonical_dir));

        let mut entry = StorageInventoryEntry::new(realm_label.clone(), dir.clone());
        entry.backend = backend.clone();
        match &manifest {
            // A future manifest format may have relocated storage; sweeping
            // the fixed disk layout would diagnose the wrong files while
            // normal startup correctly refuses the realm typed.
            Ok(summary) if summary.manifest_format > SUPPORTED_MANIFEST_FORMAT => {
                diagnosis.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Error,
                        FINDING_MANIFEST_FROM_THE_FUTURE,
                        format!(
                            "realm manifest format {} is newer than the supported \
                             {SUPPORTED_MANIFEST_FORMAT}; diagnose with the newer binary — the \
                             fixed disk layout is not swept",
                            summary.manifest_format
                        ),
                    )
                    .with_path(manifest_path.clone())
                    .with_realm(realm_label.clone()),
                );
            }
            Ok(summary) => {
                if let Some(provider) = summary.provider_name() {
                    // Storage lives with the external provider; the disk
                    // layout under this directory is not the realm's data.
                    diagnosis.findings.push(
                        StorageFinding::new(
                            FindingSeverity::Info,
                            FINDING_EXTERNAL_PROVIDER_REALM,
                            format!(
                                "realm is pinned to external storage provider '{provider}'; \
                                 diagnosis belongs to that provider's migrator, not the disk \
                                 sweep"
                            ),
                        )
                        .with_path(manifest_path.clone())
                        .with_realm(realm_label.clone()),
                    );
                } else {
                    diagnose_realm_dir(
                        &dir,
                        &realm_label,
                        backend.as_deref(),
                        &mut entry,
                        diagnosis,
                    );
                }
            }
            // Unreadable/wrong-typed manifest (already a finding above): the
            // on-disk data is still real; diagnose it.
            Err(_) => {
                diagnose_realm_dir(&dir, &realm_label, None, &mut entry, diagnosis);
            }
        }
        diagnosis.inventory.push(entry);
    }
}

/// The sanitized realm slug of a first-start reservation marker file name
/// (`.realm-first-start.<sanitized>.lock`), `None` for anything else.
fn first_start_marker_slug(path: &Path) -> Option<&str> {
    path.file_name()?
        .to_str()?
        .strip_prefix(FIRST_START_MARKER_PREFIX)?
        .strip_suffix(FIRST_START_MARKER_SUFFIX)
        .filter(|slug| !slug.is_empty())
}

/// Doctor's lenient view of the marker payload (`realm.rs` writes
/// `{realm_id, pid, created_at_unix}`); a torn write falls back to mtime.
#[derive(Debug, Deserialize)]
struct FirstStartMarkerSummary {
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    created_at_unix: Option<u64>,
}

/// First-start reservation census over one candidate root: a recent marker
/// is normal cross-root first-start coordination; a stale one is a crash
/// leftover that the next first start of the realm removes by age-based
/// takeover.
fn sweep_first_start_markers(
    markers: &[PathBuf],
    realm_filter: Option<&str>,
    diagnosis: &mut StorageDiagnosis,
) {
    for path in markers {
        let Some(slug) = first_start_marker_slug(path) else {
            continue;
        };
        let payload = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<FirstStartMarkerSummary>(&bytes).ok());
        let realm_label = payload
            .as_ref()
            .and_then(|marker| marker.realm_id.clone())
            .unwrap_or_else(|| slug.to_string());
        if let Some(filter) = realm_filter
            && slug != sanitize_realm_id(filter)
            && realm_label != filter
        {
            continue;
        }
        // Payload timestamp first, mtime as the torn-write fallback
        // (mirrors the store's own takeover check). Unknown age reports
        // stale: freshness that cannot be certified is not assumed.
        let age = payload
            .as_ref()
            .and_then(|marker| marker.created_at_unix)
            .map(|created| Duration::from_secs(now_unix_secs().saturating_sub(created)))
            .or_else(|| {
                std::fs::metadata(path)
                    .ok()
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            });
        let finding = match age {
            Some(age) if age <= FIRST_START_MARKER_STALE_AFTER => StorageFinding::new(
                FindingSeverity::Info,
                FINDING_FIRST_START_MARKER,
                "recent first-start reservation marker (a realm first start is in flight or \
                 just completed)",
            ),
            _ => StorageFinding::new(
                FindingSeverity::Warning,
                FINDING_FIRST_START_MARKER,
                format!(
                    "stale first-start reservation marker (older than {}s; the holder likely \
                     crashed mid-first-start); the next first start of this realm removes it \
                     by age-based takeover",
                    FIRST_START_MARKER_STALE_AFTER.as_secs()
                ),
            ),
        };
        diagnosis
            .findings
            .push(finding.with_path(path.clone()).with_realm(realm_label));
    }
}

/// Probe a candidate database path; absent is normal, wrong-typed or
/// unprobeable paths are findings. Returns whether a regular file is there.
fn probe_database_file(db_path: &Path, realm: &str, diagnosis: &mut StorageDiagnosis) -> bool {
    match probe_required_file(db_path) {
        PathProbe::File => true,
        PathProbe::Absent => false,
        PathProbe::WrongType(kind) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_STORAGE_PATH_WRONG_TYPE,
                    format!("database path is {kind}, not a regular file"),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
            false
        }
        PathProbe::Unreadable(err) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_DATABASE_UNREADABLE,
                    format!("cannot probe database file metadata: {err}"),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
            false
        }
    }
}

fn diagnose_realm_dir(
    realm_dir: &Path,
    realm: &str,
    backend: Option<&str>,
    entry: &mut StorageInventoryEntry,
    diagnosis: &mut StorageDiagnosis,
) {
    let mut sessions_db_swept = false;
    let mut runtime_db_swept = false;
    for (relative, expected_domains) in REALM_DATABASE_FILES {
        let db_path = realm_dir.join(relative);
        if !probe_database_file(&db_path, realm, diagnosis) {
            continue;
        }
        if *relative == "sessions.sqlite3" {
            sessions_db_swept = true;
        }
        if *relative == "runtime.sqlite3" {
            runtime_db_swept = true;
        }
        entry.databases.push(inspect_database(
            &db_path,
            expected_domains,
            realm,
            diagnosis,
        ));
    }

    // Per-mob databases are enumerated dynamically (`mobs/<name>.db`),
    // mirroring `enumerate_realm_sqlite_files` in migrate.rs; each stamps
    // the `mob` ledger domain.
    if let Ok(dir_entries) = std::fs::read_dir(realm_dir.join("mobs")) {
        let mut mob_dbs: Vec<PathBuf> = dir_entries
            .filter_map(Result::ok)
            .map(|dir_entry| dir_entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("db"))
            .collect();
        mob_dbs.sort();
        for db_path in mob_dbs {
            if !probe_database_file(&db_path, realm, diagnosis) {
                continue;
            }
            entry
                .databases
                .push(inspect_database(&db_path, &["mob"], realm, diagnosis));
            census_operator_instruction_mob_events(&db_path, realm, diagnosis);
            census_operator_instruction_mob_totals(&db_path, realm, diagnosis);
        }
    }

    if let Some("sqlite") = backend {
        let sessions_db = realm_dir.join("sessions.sqlite3");
        if sessions_db_swept {
            // No schema preflight: doctor must open future files to
            // report them (module safety contract).
            match meerkat_sqlite::open(&sessions_db, meerkat_sqlite::ConnectionProfile::ReadOnly) {
                Ok(conn) => {
                    // One deferred read transaction so the blob sweep and
                    // storage-footprint census observe a single SQLite
                    // snapshot: a live
                    // legacy-to-strand migration landing between separate
                    // autocommit queries could otherwise move a session
                    // out of both views (or let the footprint census
                    // charge one session both its strand rows and the
                    // blob row those rows were just built from). The
                    // first SELECT inside the transaction establishes the
                    // snapshot.
                    match conn.unchecked_transaction() {
                        Ok(tx) => {
                            sweep_dangling_blobs(&tx, realm_dir, &sessions_db, realm, diagnosis);
                            census_storage_footprint(&tx, &sessions_db, realm, diagnosis);
                            census_operator_instruction_envelopes(
                                &tx,
                                &sessions_db,
                                realm,
                                diagnosis,
                            );
                            census_operator_instruction_late_entries(
                                &tx,
                                &sessions_db,
                                realm,
                                diagnosis,
                            );
                        }
                        Err(err) => {
                            diagnosis.findings.push(
                                StorageFinding::new(
                                    FindingSeverity::Error,
                                    FINDING_DATABASE_UNREADABLE,
                                    format!("cannot begin read-snapshot transaction: {err}"),
                                )
                                .with_path(sessions_db.clone())
                                .with_realm(realm),
                            );
                        }
                    }
                }
                Err(_) => {
                    // Already reported by inspect_database above.
                }
            }
        }
    }

    // A JSONL realm keeps its session documents in its WholeBlob runtime
    // store, not beside the JSONL files.
    if let Some("jsonl") = backend
        && runtime_db_swept
    {
        census_runtime_store_instruction_envelopes(
            &realm_dir.join("runtime.sqlite3"),
            realm,
            diagnosis,
        );
    }

    diagnose_jsonl_session_index_projection(realm_dir, realm, backend, diagnosis);

    sweep_artifacts(realm_dir, realm, diagnosis);
}

/// Compare an existing JSONL metadata index with its canonical session files.
///
/// This is warning-only and read-only. An absent index is a normal lazy state:
/// the first store open builds it, so there is no projection to diagnose yet.
fn diagnose_jsonl_session_index_projection(
    realm_dir: &Path,
    realm: &str,
    backend: Option<&str>,
    diagnosis: &mut StorageDiagnosis,
) {
    if backend != Some("jsonl") {
        return;
    }
    let jsonl_dir = realm_dir.join("sessions_jsonl");
    let index_path = jsonl_dir.join("session_index.sqlite3");
    if !index_path.is_file() {
        return;
    }

    let mut authority_ids = HashSet::new();
    let mut authority_meta = HashMap::new();
    let mut authority_unreadable = 0usize;
    match std::fs::read_dir(&jsonl_dir) {
        Ok(entries) => {
            for entry in entries {
                let Ok(entry) = entry else {
                    authority_unreadable = authority_unreadable.saturating_add(1);
                    continue;
                };
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                    continue;
                }
                let Some(id) = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_owned)
                else {
                    authority_unreadable = authority_unreadable.saturating_add(1);
                    continue;
                };
                authority_ids.insert(id.clone());
                let meta = std::fs::read(&path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Session>(&bytes).ok())
                    .map(|session| SessionMeta::from(&session))
                    .and_then(|meta| serde_json::to_value(meta).ok());
                match meta {
                    Some(meta) => {
                        authority_meta.insert(id, meta);
                    }
                    None => authority_unreadable = authority_unreadable.saturating_add(1),
                }
            }
        }
        Err(_) => authority_unreadable = authority_unreadable.saturating_add(1),
    }

    let conn = match meerkat_sqlite::open(&index_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
    {
        Ok(conn) => conn,
        // `inspect_database` already reports the typed unreadable-database
        // finding. Do not duplicate or upgrade it here.
        Err(_) => return,
    };
    if let Ok(Some(version)) = meerkat_sqlite::domain_version(&conn, "jsonl-index")
        && supported_domain_version("jsonl-index").is_some_and(|supported| version > supported)
    {
        // The schema-from-the-future finding owns this condition. An older
        // doctor must not interpret a newer projection layout.
        return;
    }
    if !matches!(table_exists(&conn, "session_index"), Ok(true)) {
        return;
    }

    let rows = match crate::index::SqliteSessionIndex::read_all_meta_rows(&conn) {
        Ok(rows) => rows,
        Err(_) => return,
    };
    let projection_rows = rows.len();
    let mut projection_ids = HashSet::new();
    let mut projection_meta = HashMap::new();
    let mut projection_unreadable = 0usize;
    for (id, bytes) in rows {
        projection_ids.insert(id.clone());
        let meta = serde_json::from_slice::<SessionMeta>(&bytes)
            .ok()
            .and_then(|meta| serde_json::to_value(meta).ok());
        match meta {
            Some(meta) => {
                projection_meta.insert(id, meta);
            }
            None => projection_unreadable = projection_unreadable.saturating_add(1),
        }
    }

    let missing = authority_ids
        .iter()
        .filter(|id| !projection_ids.contains(*id))
        .count();
    let extra = projection_ids
        .iter()
        .filter(|id| !authority_ids.contains(*id))
        .count();
    let mismatched = authority_meta
        .iter()
        .filter(|(id, meta)| projection_meta.get(*id).is_some_and(|other| other != *meta))
        .count();
    if missing == 0
        && extra == 0
        && mismatched == 0
        && authority_unreadable == 0
        && projection_unreadable == 0
    {
        return;
    }

    diagnosis.findings.push(
        StorageFinding::new(
            FindingSeverity::Warning,
            FINDING_JSONL_SESSION_INDEX_DIVERGED,
            format!(
                "JSONL session index projection differs from canonical session files: \
                 authority=jsonl-session-file projection=jsonl-session-index lag=diverged \
                 rebuildable=true authority_rows={} projection_rows={projection_rows} \
                 missing={missing} extra={extra} mismatched={mismatched} \
                 authority_unreadable={authority_unreadable} \
                 projection_unreadable={projection_unreadable}; listing refuses with a typed \
                 projection error until the index is rebuilt",
                authority_ids.len(),
            ),
        )
        .with_path(index_path)
        .with_realm(realm),
    );
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, rusqlite::Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn inspect_database(
    db_path: &Path,
    expected_domains: &[&str],
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) -> DatabaseInventory {
    let mut inventory = DatabaseInventory::new(db_path.to_path_buf());
    // No schema preflight: inspecting (and reporting) future-versioned
    // ledgers is this function's job.
    let conn = match meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly) {
        Ok(conn) => conn,
        Err(err) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_DATABASE_UNREADABLE,
                    format!("cannot open database read-only: {err}"),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
            return inventory;
        }
    };

    match read_ledger_rows(&conn) {
        Ok(Some(rows)) => {
            for (domain, version) in &rows {
                match supported_domain_version(domain) {
                    Some(supported) if *version > supported => {
                        diagnosis.findings.push(
                            StorageFinding::new(
                                FindingSeverity::Error,
                                FINDING_SCHEMA_FROM_THE_FUTURE,
                                format!(
                                    "ledger domain '{domain}' is at version {version} but this \
                                     binary supports at most {supported}; refuse to open with an \
                                     older binary (rollback candidate fails certification)"
                                ),
                            )
                            .with_path(db_path.to_path_buf())
                            .with_realm(realm),
                        );
                    }
                    Some(_) => {}
                    // Known domain owned above this crate in the dependency
                    // order: inventoried below, version judged only by the
                    // owning store.
                    None if KNOWN_LEDGER_DOMAINS.contains(&domain.as_str()) => {}
                    None => {
                        diagnosis.findings.push(
                            StorageFinding::new(
                                FindingSeverity::Warning,
                                FINDING_UNKNOWN_LEDGER_DOMAIN,
                                format!(
                                    "ledger domain '{domain}' (version {version}) is not in this \
                                     binary's domain registry — likely stamped by a newer or \
                                     foreign binary; its schema version cannot be certified here"
                                ),
                            )
                            .with_path(db_path.to_path_buf())
                            .with_realm(realm),
                        );
                    }
                }
                inventory.domains.push((domain.clone(), Some(*version)));
            }
            for expected in expected_domains {
                if !rows.iter().any(|(domain, _)| domain == expected) {
                    inventory.domains.push(((*expected).to_string(), None));
                }
            }
        }
        Ok(None) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Warning,
                    FINDING_NO_SCHEMA_LEDGER,
                    "existing database has no meerkat_schema ledger; current store opens \
                     initialize only domains that own no existing objects and refuse \
                     unversioned owned schemas. If this state predates the 0.8.10 durable-state \
                     floor, run `rkat storage migrate --apply --bridge-pre-0-8-10` once before \
                     retrying the original command",
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
            for expected in expected_domains {
                inventory.domains.push(((*expected).to_string(), None));
            }
        }
        Err(err) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_DATABASE_UNREADABLE,
                    format!("cannot read schema ledger: {err}"),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
        }
    }
    inventory
}

/// `Ok(None)` = no ledger table; `Ok(Some(rows))` = every ledger row.
fn read_ledger_rows(conn: &Connection) -> Result<Option<Vec<(String, i64)>>, rusqlite::Error> {
    if !table_exists(conn, "meerkat_schema")? {
        return Ok(None);
    }
    let mut statement =
        conn.prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(rows))
}

/// The on-disk object path `FsBlobStore` uses for a canonical blob id:
/// `<blobs>/<first-2-hex>/<hex>.json`.
fn blob_object_path(blobs_root: &Path, blob_id: &BlobId) -> Option<PathBuf> {
    if !blob_id.is_canonical_sha256() {
        return None;
    }
    let key = blob_id.as_str().strip_prefix("sha256:")?;
    let prefix = key.get(0..2).unwrap_or("xx");
    Some(blobs_root.join(prefix).join(format!("{key}.json")))
}

fn collect_content_block_blob_refs(blocks: &[ContentBlock], refs: &mut Vec<BlobId>) {
    for block in blocks {
        if let Some((_, blob_id)) = block.image_blob_ref() {
            refs.push(blob_id.clone());
        }
    }
}

fn collect_message_blob_refs(message: &Message, refs: &mut Vec<BlobId>) {
    match message {
        Message::User(user) => collect_content_block_blob_refs(&user.content, refs),
        Message::ToolResults { results, .. } => {
            for result in results {
                collect_content_block_blob_refs(&result.content, refs);
            }
        }
        Message::SystemNotice(notice) => {
            for block in &notice.blocks {
                match block {
                    SystemNoticeBlock::Comms { content, .. }
                    | SystemNoticeBlock::ExternalEvent { content, .. }
                    | SystemNoticeBlock::RuntimeNotice { content, .. } => {
                        collect_content_block_blob_refs(content, refs);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// Per-database accounting for dangling blob references.
///
/// `seen` makes duplicate checks O(1) per reference; collection into
/// `reported` stops at [`DANGLING_BLOB_REPORT_CAP`] and the remainder is
/// only counted, so a hugely damaged realm costs linear time and bounded
/// report memory instead of a quadratic scan over an unbounded list.
struct DanglingCollector {
    /// blob id → object file exists (each blob probed on disk once).
    existence: HashMap<String, bool>,
    /// Distinct (session id, blob id) pairs already accounted.
    seen: HashSet<(String, String)>,
    reported: Vec<(String, BlobId)>,
    overflow: usize,
}

impl DanglingCollector {
    fn new() -> Self {
        Self {
            existence: HashMap::new(),
            seen: HashSet::new(),
            reported: Vec::new(),
            overflow: 0,
        }
    }

    fn record(&mut self, blobs_root: &Path, session_id: &str, refs: Vec<BlobId>) {
        for blob_id in refs {
            let exists = *self
                .existence
                .entry(blob_id.as_str().to_string())
                .or_insert_with(|| {
                    blob_object_path(blobs_root, &blob_id).is_some_and(|path| path.is_file())
                });
            if exists {
                continue;
            }
            let key = (session_id.to_string(), blob_id.as_str().to_string());
            if !self.seen.insert(key) {
                continue;
            }
            if self.reported.len() < DANGLING_BLOB_REPORT_CAP {
                self.reported.push((session_id.to_string(), blob_id));
            } else {
                self.overflow += 1;
            }
        }
    }

    fn total(&self) -> usize {
        self.reported.len() + self.overflow
    }
}

/// Dangling session→blob reference sweep (sqlite backend): decode persisted
/// live messages and strand messages, walk them for
/// `ImageData::Blob { blob_id }`, and probe the realm's `blobs/` directory
/// for each referenced object. Callers pass a connection holding the
/// per-database read snapshot (see `diagnose_realm_dir`).
///
/// Inline documents are read through a raw borrowed `messages`/metadata lens.
/// Current compact graphs cross core's raw persisted-graph verifier before
/// live messages are inspected, so dropping typed [`meerkat_core::Session`]
/// hydration does not also drop current-graph corruption detection. Released
/// 0.8.10 graphs get an exact raw physical-shape/footprint check here; their
/// arbitrary-base rebase semantics remain with the one-time full-ingress
/// authority instead of being normalized by a read-only diagnostic.
#[derive(Deserialize)]
struct SessionLiveMessagesLens<'a> {
    #[serde(borrow)]
    messages: Vec<&'a serde_json::value::RawValue>,
    #[serde(borrow, default)]
    metadata: BTreeMap<String, &'a serde_json::value::RawValue>,
}

fn collect_inline_session_blob_refs(document: &[u8]) -> Result<Vec<BlobId>, ()> {
    let lens: SessionLiveMessagesLens<'_> = serde_json::from_slice(document).map_err(|_| ())?;
    if let Some(graph) = lens.metadata.get(SESSION_TRANSCRIPT_HISTORY_STATE_KEY) {
        let format: InlineHistoryFormatLens<'_> =
            serde_json::from_str(graph.get()).map_err(|_| ())?;
        match format.format {
            Some(TRANSCRIPT_HISTORY_FORMAT_CURRENT) => {
                validate_current_persisted_transcript_history_slice(graph.get().as_bytes())
                    .map_err(|_| ())?;
            }
            Some(_) => return Err(()),
            // Released 0.8.10 rebase entries may reference arbitrary earlier
            // bodies, so exact semantic verification is intentionally the
            // one-time full-ingress/migration authority. Doctor checks the
            // frozen physical wire shape and reports its full-body footprint
            // without normalizing or retaining every historical body.
            None if measure_inline_history(graph).is_some() => {}
            None => return Err(()),
        }
    }
    let mut refs = Vec::new();
    for raw in lens.messages {
        let message: Message = serde_json::from_str(raw.get()).map_err(|_| ())?;
        collect_message_blob_refs(&message, &mut refs);
    }
    Ok(refs)
}

fn sweep_dangling_blobs(
    conn: &Connection,
    realm_dir: &Path,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    let blobs_root = realm_dir.join("blobs");
    let mut collector = DanglingCollector::new();
    let mut undecodable = 0usize;

    let result = (|| -> Result<(), rusqlite::Error> {
        let heads_exist = table_exists(conn, "session_heads")?;
        if table_exists(conn, "session_strand_messages")? {
            let mut statement = conn.prepare(
                "SELECT session_id, message_json FROM session_strand_messages \
                 ORDER BY session_id, strand, seq",
            )?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let session_id: String = row.get(0)?;
                let message_json: JsonColumnBytes = row.get(1)?;
                match serde_json::from_slice::<Message>(&message_json.into_bytes()) {
                    Ok(message) => {
                        let mut refs = Vec::new();
                        collect_message_blob_refs(&message, &mut refs);
                        collector.record(&blobs_root, &session_id, refs);
                    }
                    Err(_) => undecodable += 1,
                }
            }
        }
        if table_exists(conn, "sessions")? {
            // Sessions with a head row keep their blob row only as a frozen
            // migration archive; their live transcript is the strand rows
            // already swept above.
            let sql = if heads_exist {
                "SELECT session_id, session_json FROM sessions \
                 WHERE session_id NOT IN (SELECT session_id FROM session_heads) \
                 ORDER BY session_id"
            } else {
                "SELECT session_id, session_json FROM sessions ORDER BY session_id"
            };
            let mut statement = conn.prepare(sql)?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let session_id: String = row.get(0)?;
                let session_json: JsonColumnBytes = row.get(1)?;
                match collect_inline_session_blob_refs(&session_json.into_bytes()) {
                    Ok(refs) => collector.record(&blobs_root, &session_id, refs),
                    Err(()) => undecodable += 1,
                }
            }
        }
        Ok(())
    })();

    if let Err(err) = result {
        diagnosis.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DATABASE_UNREADABLE,
                format!("dangling-blob sweep query failed: {err}"),
            )
            .with_path(db_path.to_path_buf())
            .with_realm(realm),
        );
        return;
    }

    let total = collector.total();
    for (session_id, blob_id) in &collector.reported {
        let mut finding = StorageFinding::new(
            FindingSeverity::Error,
            FINDING_DANGLING_BLOB_REFERENCE,
            format!("session {session_id} references missing blob {blob_id}"),
        )
        .with_realm(realm);
        if let Some(expected) = blob_object_path(&blobs_root, blob_id) {
            finding = finding.with_path(expected);
        } else {
            finding = finding.with_path(db_path.to_path_buf());
        }
        diagnosis.findings.push(finding);
    }
    if collector.overflow > 0 {
        diagnosis.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DANGLING_BLOB_REFERENCE,
                format!(
                    "{} additional dangling blob reference(s) not listed individually \
                     ({total} total)",
                    collector.overflow
                ),
            )
            .with_path(db_path.to_path_buf())
            .with_realm(realm),
        );
    }
    if undecodable > 0 {
        // Error severity: these are canonical live-message representations
        // (strand rows, or the messages/graph projection of a blob row with no
        // head). Current inline graphs cross core's raw verifier; released
        // graphs cross the frozen physical-shape lens and retain their exact
        // semantic authority at full ingress. Doctor itself does not normalize
        // them or own a parallel graph-validation algorithm.
        diagnosis.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_SESSION_DOCUMENT_UNDECODABLE,
                format!(
                    "{undecodable} persisted live-message or transcript-graph projection(s) did \
                     not validate during the blob-reference sweep"
                ),
            )
            .with_path(db_path.to_path_buf())
            .with_realm(realm),
        );
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Storage footprint census: durable bytes vs live conversation.
// ─────────────────────────────────────────────────────────────────────────

/// The head row's classification key for the strand pass.
#[derive(Debug)]
struct HeadKey {
    /// `session_heads.strand`: the strand carrying the live transcript.
    strand: String,
    /// `session_heads.message_count`: rows `0..message_count` of that strand
    /// are the live transcript; everything else is retained history.
    message_count: u64,
}

/// One session's measured durable footprint, in bytes actually stored.
#[derive(Debug, Default)]
struct SessionFootprint {
    /// Head-row identity. `None` means no usable `session_heads` row, so the
    /// session is an inline WholeBlob document (or its head row is
    /// unmeasurable).
    head: Option<HeadKey>,
    /// `session_heads.head_json` + `session_heads.metadata_json`.
    head_bytes: u64,
    /// Immutable JSON payload bytes in `session_head_metadata_cells` and
    /// `session_head_metadata_states`. Reference, delta, and lineage rows are
    /// counted separately but have no JSON payload to byte-measure.
    head_metadata_bytes: u64,
    /// Every `session_strand_messages` row for this session.
    strand_bytes: u64,
    /// The live head-strand prefix — the transcript a resume actually loads.
    live_strand_bytes: u64,
    /// Distinct strands carrying at least one measured row.
    strands: u64,
    /// `session_rewrites.commit_json`.
    rewrite_bytes: u64,
    /// `session_rewrites` rows.
    rewrite_rows: u64,
    /// `sessions.session_json`: the live document for a legacy session, a
    /// frozen archive for a head-canonical one. Durable either way.
    blob_bytes: u64,
    /// Legacy inline document only: the serialized live `messages` array.
    inline_live_bytes: u64,
    /// Inline document only: exact serialized compact anchor payload.
    inline_graph_anchor_bytes: u64,
    /// Inline document only: exact serialized compact occurrence-edge
    /// payloads.
    inline_graph_edge_bytes: u64,
    /// Inline document only: compact occurrence edges (one per rewrite).
    inline_graph_edges: u64,
    /// Inline document only: exact serialized transcript-history graph,
    /// including its rolling-prefix witnesses.
    inline_graph_bytes: u64,
    /// Exact released-0.8.10 inline document only: full revision bodies.
    inline_released_revision_bodies: u64,
    /// Exact released-0.8.10 inline document only: rewrite commits.
    inline_released_commits: u64,
    /// The inline graph's physical representation. `None` means there is no
    /// transcript-history graph.
    inline_graph_kind: Option<InlineGraphKind>,
    /// `session_strand_messages` rows whose session has no usable
    /// `session_heads` row. `append_messages` lands strand rows and
    /// `save_head` mints the head row in a separate transaction
    /// (`crates/meerkat-store/src/sqlite_store.rs`), so this is a legitimate
    /// durable state, not corruption — but without the head key the rows'
    /// live-or-retained split is unknowable. The strand pool counts the
    /// same rows in its unclassified bucket.
    headless_strand_rows: u64,
    /// Some durable part of this session could not be measured, so it is
    /// excluded from every ratio finding (reported unknown, never healthy).
    unmeasured: bool,
}

impl SessionFootprint {
    /// Head-canonical sessions are measured across the head/strand/rewrite
    /// tables; the rest are inline WholeBlob documents.
    fn head_canonical(&self) -> bool {
        self.head.is_some()
    }

    /// Every durable byte the session owns, across every measured table.
    fn document_bytes(&self) -> u64 {
        self.head_bytes
            .saturating_add(self.head_metadata_bytes)
            .saturating_add(self.strand_bytes)
            .saturating_add(self.rewrite_bytes)
            .saturating_add(self.blob_bytes)
    }

    /// The transcript a resume loads — the only bytes the conversation needs.
    fn live_bytes(&self) -> u64 {
        if self.head_canonical() {
            self.live_strand_bytes
        } else {
            self.inline_live_bytes
        }
    }

    fn reclaimable_bytes(&self) -> u64 {
        self.document_bytes().saturating_sub(self.live_bytes())
    }

    /// Retained revisions besides the live one: one per non-head strand for
    /// a head-canonical session.
    fn retained_revisions(&self) -> u64 {
        self.strands.saturating_sub(1)
    }

    fn rewrite_commits(&self) -> u64 {
        self.rewrite_rows
    }

    /// Describe exactly what the inline document stores. Current compact
    /// graphs retain one anchor and occurrence deltas; they do not retain one
    /// full transcript body per revision.
    fn inline_graph_description(&self) -> String {
        match self.inline_graph_kind {
            Some(InlineGraphKind::Compact) => format!(
                "compact transcript graph inline in sessions.session_json: 1 anchor / {}, {} \
                 occurrence edge(s) / {}, {} total graph bytes including rolling witnesses",
                format_bytes(self.inline_graph_anchor_bytes),
                self.inline_graph_edges,
                format_bytes(self.inline_graph_edge_bytes),
                format_bytes(self.inline_graph_bytes),
            ),
            Some(InlineGraphKind::Released0810) => format!(
                "released-0.8.10 full-body transcript graph inline in sessions.session_json: {} \
                 revision bod(ies), {} rewrite commit(s), {} total graph bytes",
                self.inline_released_revision_bodies,
                self.inline_released_commits,
                format_bytes(self.inline_graph_bytes),
            ),
            None => "no inline transcript-history graph".to_string(),
        }
    }

    /// A session holding strand rows with no usable head row. Its strand
    /// bytes have an unknowable live-or-retained split — the head save that
    /// would classify them has not landed (or did not read back) — so every
    /// ratio finding must fail closed and exclude it: reading it as a
    /// inline WholeBlob document would claim bytes live in
    /// `sessions.session_json` for a session that may have no row there at
    /// all, and firing the mass-alone arm would treat "live is unknown" as
    /// "live is zero".
    fn split_unclassifiable(&self) -> bool {
        !self.head_canonical() && self.headless_strand_rows > 0
    }

    /// Warn-worthy: fully measured, at least [the floor] of reclaimable
    /// bytes, and past the ratio. A session with a KNOWN-empty live
    /// transcript cannot have a ratio, so mass alone decides there; a
    /// session whose live bytes are unknowable ([`split_unclassifiable`])
    /// is excluded outright rather than guessed at.
    ///
    /// [the floor]: STORAGE_CENSUS_RECLAIMABLE_FLOOR_BYTES
    /// [`split_unclassifiable`]: SessionFootprint::split_unclassifiable
    fn is_oversized(&self) -> bool {
        if self.unmeasured
            || self.split_unclassifiable()
            || self.reclaimable_bytes() < STORAGE_CENSUS_RECLAIMABLE_FLOOR_BYTES
        {
            return false;
        }
        let live = self.live_bytes();
        live == 0 || self.document_bytes() as f64 / live as f64 >= TRANSCRIPT_HISTORY_RATIO_WARN
    }
}

/// The `session_strand_messages` pool, classified against the head rows.
#[derive(Debug, Default)]
struct StrandPoolCensus {
    sessions: u64,
    rows: u64,
    bytes: u64,
    live_rows: u64,
    live_bytes: u64,
    retained_rows: u64,
    retained_bytes: u64,
    /// Rows whose session has no usable head row: real durable bytes that
    /// cannot be classified live-or-retained, so they are never counted as
    /// either.
    unclassified_rows: u64,
    unclassified_bytes: u64,
    /// `session_strand_links` supersession rows. Counted, not byte-measured:
    /// the row carries no JSON payload, only the splice span that lets a
    /// superseded strand stop storing a whole transcript copy.
    links: u64,
}

/// Frozen `sessions.session_json` rows behind a `session_heads` row.
#[derive(Debug, Default)]
struct FrozenArchiveCensus {
    sessions: u64,
    bytes: u64,
    /// Rows in a legacy `runtime_session_snapshots` table sharing this
    /// database file (see [`legacy_runtime_snapshot_rows`]).
    legacy_runtime_snapshots: u64,
}

/// Authenticated HeadCanonical metadata cells, state transitions, and exact
/// owner references. JSON payload bytes are measured with SQLite `LENGTH`;
/// doctor never parses or allocates the accumulated metadata map.
#[derive(Debug, Default)]
struct HeadMetadataPoolCensus {
    cell_rows: u64,
    cell_bytes: u64,
    current_rows: u64,
    state_rows: u64,
    state_identity_bytes: u64,
    delta_rows: u64,
    physical_refs: u64,
    runtime_refs: u64,
    unknown_refs: u64,
    lineage_rows: u64,
}

/// What the census could not measure (fail-closed accounting).
#[derive(Debug, Default)]
struct CensusGaps {
    /// Durable rows whose length/count columns did not read back as a
    /// non-negative integer.
    rows: u64,
    /// Legacy inline documents whose JSON did not parse far enough to split
    /// live transcript from retained history.
    documents: u64,
    /// Sessions holding `session_strand_messages` rows but no usable
    /// `session_heads` row ([`SessionFootprint::split_unclassifiable`]):
    /// their live-or-retained split is unknowable, so the ratio findings
    /// exclude them and this census says so instead of certifying them
    /// healthy. The strand pool's unclassified bucket carries the same
    /// rows' bytes.
    headless_strand_sessions: u64,
    /// Pools whose census query failed outright (each also reported as
    /// [`FINDING_DATABASE_UNREADABLE`]).
    pools: Vec<&'static str>,
}

impl CensusGaps {
    fn is_empty(&self) -> bool {
        self.rows == 0
            && self.documents == 0
            && self.headless_strand_sessions == 0
            && self.pools.is_empty()
    }

    /// Record a pool the census could not query at all, and report it with
    /// the same code the rest of doctor uses for an unreadable database.
    fn pool_unreadable(
        &mut self,
        pool: &'static str,
        error: &rusqlite::Error,
        db_path: &Path,
        realm: &str,
        diagnosis: &mut StorageDiagnosis,
    ) {
        self.pools.push(pool);
        diagnosis.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DATABASE_UNREADABLE,
                format!("storage census query over `{pool}` failed: {error}"),
            )
            .with_path(db_path.to_path_buf())
            .with_realm(realm),
        );
    }

    /// Suffix every aggregate message carries when the census is partial, so
    /// no number in this report can be read as complete when it is not.
    fn exclusion_note(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        format!(
            " — partial census: {} unmeasurable row(s), {} unmeasurable document(s), {} \
             head-less strand session(s) and {} unreadable pool(s) are excluded from these \
             numbers (see `{FINDING_STORAGE_CENSUS_UNMEASURED}`)",
            self.rows,
            self.documents,
            self.headless_strand_sessions,
            self.pools.len()
        )
    }
}

/// A durable count/length column read fail-closed: NULL or negative is not a
/// measurement.
fn measured_u64(value: Option<i64>) -> Option<u64> {
    value.and_then(|value| u64::try_from(value).ok())
}

/// Byte counts as an operator reads them.
fn format_bytes(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;
    const KIB: u64 = 1 << 10;
    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// `durable ÷ live`, or an explicit "no live bytes" — never a fabricated
/// ratio over a zero denominator.
fn format_ratio(numerator: u64, denominator: u64) -> String {
    if denominator == 0 {
        return "n/a, no live bytes measured".to_string();
    }
    format!("{:.1}x", numerator as f64 / denominator as f64)
}

/// Read-only storage-footprint census over one sqlite session database (see
/// the module docs). Callers pass a connection holding the per-database read
/// snapshot, so the passes below agree with each other and with the blob
/// sweep that shares it.
fn census_storage_footprint(
    conn: &Connection,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    let mut sessions: BTreeMap<String, SessionFootprint> = BTreeMap::new();
    let mut strand_pool = StrandPoolCensus::default();
    let mut archives = FrozenArchiveCensus::default();
    let mut head_metadata = HeadMetadataPoolCensus::default();
    let mut gaps = CensusGaps::default();

    // Order matters: the head pass establishes the classification key the
    // strand and blob passes need. A pool that fails is reported and skipped;
    // the rest of the census still runs and says so.
    if let Err(error) = census_head_rows(conn, &mut sessions, &mut gaps) {
        gaps.pool_unreadable("session_heads", &error, db_path, realm, diagnosis);
    }
    if let Err(error) = census_strand_rows(conn, &mut sessions, &mut strand_pool, &mut gaps) {
        gaps.pool_unreadable("session_strand_messages", &error, db_path, realm, diagnosis);
    }
    if let Err(error) = census_strand_links(conn, &mut sessions, &mut strand_pool) {
        gaps.pool_unreadable("session_strand_links", &error, db_path, realm, diagnosis);
    }
    if let Err(error) = census_rewrite_rows(conn, &mut sessions, &mut gaps) {
        gaps.pool_unreadable("session_rewrites", &error, db_path, realm, diagnosis);
    }
    if let Err(error) = census_blob_rows(conn, &mut sessions, &mut archives, &mut gaps) {
        gaps.pool_unreadable("sessions", &error, db_path, realm, diagnosis);
    }
    if let Err(error) =
        census_head_metadata_rows(conn, &mut sessions, &mut head_metadata, &mut gaps)
    {
        gaps.pool_unreadable(
            "session_head_metadata_cells + session_head_metadata_current + \
             session_head_metadata_states + session_head_metadata_state_deltas + \
             session_head_metadata_refs + session_head_metadata_head_lineage",
            &error,
            db_path,
            realm,
            diagnosis,
        );
    }
    // Classification, not measurement, is what failed for these sessions —
    // but the consequence is the same: their footprint is unknown, and every
    // finding below must carry that instead of certifying them healthy.
    gaps.headless_strand_sessions = sessions
        .values()
        .filter(|footprint| footprint.split_unclassifiable())
        .count() as u64;

    report_oversized_sessions(&sessions, &gaps, db_path, realm, diagnosis);
    report_inline_graph_pool(&sessions, &gaps, db_path, realm, diagnosis);
    report_strand_pool(&strand_pool, &gaps, db_path, realm, diagnosis);
    report_frozen_archives(&archives, &gaps, db_path, realm, diagnosis);
    report_head_metadata_pool(&head_metadata, &gaps, db_path, realm, diagnosis);
    report_census_gaps(&gaps, db_path, realm, diagnosis);
}

/// The most session ids the operator-instruction envelope finding names.
const OPERATOR_INSTRUCTION_ENVELOPE_REPORT_CAP: usize = 50;

/// Envelope lens of a session document: its version only.
#[derive(Deserialize)]
struct EnvelopeVersionLens {
    version: u32,
}

/// Whether a session document is written at `envelope`. An undecodable
/// document is not; the blob sweep and the runtime store's own reads report
/// it.
fn document_is_at_envelope(document: JsonColumnBytes, envelope: u32) -> bool {
    serde_json::from_slice::<EnvelopeVersionLens>(&document.into_bytes())
        .is_ok_and(|lens| lens.version == envelope)
}

/// Stored mob event lens: its schema version only.
#[derive(Deserialize)]
struct StoredMobEventVersionLens {
    schema_version: u64,
}

/// How many events of one mob database are written at mob event schema
/// `schema_version`. An event that does not decode as a stored mob event is
/// not counted; the mob store's own reads report it.
fn mob_events_at_schema(conn: &Connection, schema_version: u32) -> Result<u64, rusqlite::Error> {
    if !table_exists(conn, "mob_events")? {
        return Ok(0);
    }
    let mut statement = conn.prepare("SELECT event_json FROM mob_events ORDER BY cursor")?;
    let mut rows = statement.query([])?;
    let mut count = 0_u64;
    while let Some(row) = rows.next()? {
        let event: JsonColumnBytes = row.get(0)?;
        if serde_json::from_slice::<StoredMobEventVersionLens>(&event.into_bytes())
            .is_ok_and(|lens| lens.schema_version == u64::from(schema_version))
        {
            count += 1;
        }
    }
    Ok(count)
}

/// How many events of one mob database's journal (its `mob_events` table)
/// are written at the operator-instruction mob event schema
/// ([`meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION`]): the
/// census behind [`FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS`], over a
/// connection the caller opened read-only. A database without a journal
/// counts 0. An event that does not decode as a stored mob event is not
/// counted; the mob store's own reads report it. It only reads.
pub fn operator_instruction_mob_events(conn: &Connection) -> Result<u64, rusqlite::Error> {
    mob_events_at_schema(
        conn,
        meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION,
    )
}

/// Census of one mob database's operator-instruction events: a mob that
/// recorded operator instructions journals them at
/// [`meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION`], which a
/// release before operator instructions refuses.
fn census_operator_instruction_mob_events(
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    let schema_version = meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION;
    // No schema preflight: doctor must open future files to report them
    // (module safety contract). A file that does not open is already
    // reported by inspect_database.
    let Ok(conn) = meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
    else {
        return;
    };
    let count = match operator_instruction_mob_events(&conn) {
        Ok(count) => count,
        Err(error) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Warning,
                    FINDING_STORAGE_CENSUS_UNMEASURED,
                    format!(
                        "could not count the mob events at the operator-instruction mob event \
                         schema {schema_version}: {error}"
                    ),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
            return;
        }
    };
    if count == 0 {
        return;
    }
    diagnosis.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS,
            format!(
                "the mob recorded operator instructions: {count} event(s) at mob event schema \
                 {schema_version}; a release before operator instructions refuses the mob typed \
                 until a roll-forward, and Core 0.9.7 and 0.9.8 stop restoring every mob of this \
                 realm at this journal: destroy the mob or move this database out of the mob root \
                 before a downgrade"
            ),
        )
        .with_path(db_path.to_path_buf())
        .with_realm(realm),
    );
}

/// The most operator instruction records of one mob a release before 0.9.15
/// serves: such a release bounds the mob as a whole at this many, and puts
/// every record of the mob in every member's snapshot, which a member
/// session bounds at this many too.
const OPERATOR_INSTRUCTION_RECORDS_BEFORE_0_9_15: u64 = 64;

/// The most bytes of Active operator instruction bodies of one mob a
/// release before 0.9.15 serves: such a release bounds the mob as a whole
/// at this many.
const OPERATOR_INSTRUCTION_ACTIVE_BYTES_BEFORE_0_9_15: u64 = 1024 * 1024;

/// Stored mob event lens: its kind's type tag and, for an operator
/// instruction record, its slot, its effect and the bytes of its body.
#[derive(Deserialize)]
struct StoredMobEventKindLens {
    event: MobEventKindEnvelopeLens,
}

#[derive(Deserialize)]
struct MobEventKindEnvelopeLens {
    kind: MobEventKindLens,
}

#[derive(Deserialize)]
struct MobEventKindLens {
    #[serde(rename = "type")]
    kind_type: String,
    #[serde(default)]
    slot: Option<MobInstructionSlotLens>,
    #[serde(default)]
    effect: Option<String>,
    #[serde(default)]
    body_bytes: u64,
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct MobInstructionSlotLens {
    namespace: String,
    key: String,
}

/// The operator instruction records one mob database's journal holds, in
/// the mob as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorInstructionMobTotals {
    /// The slots its committed records name since its last reset (a reset
    /// clears the records; a revoked record keeps its slot).
    pub records: u64,
    /// The body bytes of the records that are Active at their last
    /// committed revision.
    pub active_bytes: u64,
}

/// The totals of one mob database's operator instruction records: the
/// census behind [`FINDING_OPERATOR_INSTRUCTION_MOB_TOTALS`], over a
/// connection the caller opened read-only. A database without a journal
/// holds none, and an event that does not decode as a stored mob event is
/// not counted. It only reads.
pub fn operator_instruction_mob_totals(
    conn: &Connection,
) -> Result<OperatorInstructionMobTotals, rusqlite::Error> {
    let mut active_bytes_by_slot = BTreeMap::new();
    if table_exists(conn, "mob_events")? {
        let mut statement = conn.prepare("SELECT event_json FROM mob_events ORDER BY cursor")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let event: JsonColumnBytes = row.get(0)?;
            let Ok(lens) = serde_json::from_slice::<StoredMobEventKindLens>(&event.into_bytes())
            else {
                continue;
            };
            let kind = lens.event.kind;
            match (kind.kind_type.as_str(), kind.slot) {
                ("mob_reset", _) => active_bytes_by_slot.clear(),
                ("operator_instruction_committed", Some(slot)) => {
                    let active = kind.effect.as_deref() == Some("active");
                    active_bytes_by_slot.insert(slot, if active { kind.body_bytes } else { 0 });
                }
                _ => {}
            }
        }
    }
    Ok(OperatorInstructionMobTotals {
        records: active_bytes_by_slot.len() as u64,
        active_bytes: active_bytes_by_slot
            .values()
            .fold(0_u64, |total, bytes| total.saturating_add(*bytes)),
    })
}

/// Census of one mob database's operator instruction records: a mob whose
/// records are past [`OPERATOR_INSTRUCTION_RECORDS_BEFORE_0_9_15`] or whose
/// Active bodies are past [`OPERATOR_INSTRUCTION_ACTIVE_BYTES_BEFORE_0_9_15`]
/// in total (possible since 0.9.15, whose limits bound one member's
/// snapshot) cannot be served by an earlier release.
fn census_operator_instruction_mob_totals(
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    let Ok(conn) = meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
    else {
        return;
    };
    let totals = match operator_instruction_mob_totals(&conn) {
        Ok(totals) => totals,
        Err(error) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Warning,
                    FINDING_STORAGE_CENSUS_UNMEASURED,
                    format!("could not count the mob's operator instruction records: {error}"),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
            return;
        }
    };
    let OperatorInstructionMobTotals {
        records,
        active_bytes,
    } = totals;
    let past_records = records > OPERATOR_INSTRUCTION_RECORDS_BEFORE_0_9_15;
    if !past_records && active_bytes <= OPERATOR_INSTRUCTION_ACTIVE_BYTES_BEFORE_0_9_15 {
        return;
    }
    let deliveries = if past_records {
        ", every member's operator instruction delivery is refused by its session and retried \
         without end, and a member that needs a new session fails to build"
    } else {
        ""
    };
    diagnosis.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_OPERATOR_INSTRUCTION_MOB_TOTALS,
            format!(
                "the mob holds {records} operator instruction records with {active_bytes} bytes \
                 of Active bodies, past the {OPERATOR_INSTRUCTION_RECORDS_BEFORE_0_9_15} records \
                 or {OPERATOR_INSTRUCTION_ACTIVE_BYTES_BEFORE_0_9_15} bytes a release before \
                 0.9.15 serves in one mob: such a release starts the mob without a refusal, and \
                 then every spawn and every flow run of the mob is refused{deliveries}; before \
                 a downgrade keep this mob on 0.9.15 or later, reset it and write records \
                 within those totals again, or destroy it (a revoke keeps the record's slot)"
            ),
        )
        .with_path(db_path.to_path_buf())
        .with_realm(realm),
    );
}

/// The sessions of one database written at the operator-instruction
/// envelope (`session_envelope_version_for_document(true)`), by session id:
/// the census behind [`FINDING_OPERATOR_INSTRUCTION_ENVELOPE`], over a
/// connection the caller opened read-only (inside one read transaction, so
/// the sources below are read from one snapshot). It reads a session store's
/// head rows by their indexed `version` and its head-less documents by their
/// envelope, and a runtime store's committed boundary heads and WholeBlob
/// documents (each session's committed body, and the candidate body of a
/// run's provisional tail) by their envelope; a source whose table the
/// database does not hold is skipped. Snapshot rows from before the
/// WholeBlob authority predate the envelope and are not read. It only reads.
pub fn operator_instruction_envelope_sessions(
    conn: &Connection,
) -> Result<BTreeSet<String>, rusqlite::Error> {
    sessions_at_envelope(
        conn,
        meerkat_core::generated::session_persistence_version_authority::session_envelope_version_for_document(
            true,
        ),
    )
}

/// The sessions of one database written at `envelope` (see
/// [`operator_instruction_envelope_sessions`]).
fn sessions_at_envelope(
    conn: &Connection,
    envelope: u32,
) -> Result<BTreeSet<String>, rusqlite::Error> {
    let mut sessions = BTreeSet::new();
    let heads = table_exists(conn, "session_heads")?;
    if heads {
        let mut statement = conn.prepare(
            "SELECT session_id FROM session_heads WHERE version = ?1 ORDER BY session_id",
        )?;
        let mut rows = statement.query(rusqlite::params![i64::from(envelope)])?;
        while let Some(row) = rows.next()? {
            sessions.insert(row.get::<_, String>(0)?);
        }
    }
    let mut documents = Vec::new();
    if table_exists(conn, "sessions")? {
        documents.push(if heads {
            "SELECT session_id, session_json FROM sessions \
             WHERE session_id NOT IN (SELECT session_id FROM session_heads) ORDER BY session_id"
        } else {
            "SELECT session_id, session_json FROM sessions ORDER BY session_id"
        });
    }
    // A runtime store's committed boundary head carries the envelope of the
    // head it committed.
    if table_exists(conn, "runtime_session_authority")? {
        documents.push(
            "SELECT session_id, boundary_head_json FROM runtime_session_authority \
             ORDER BY session_id",
        );
    }
    if table_exists(conn, "runtime_whole_blob_bodies")? {
        if table_exists(conn, "runtime_whole_blob_authority")? {
            documents.push(
                "SELECT authority.session_id, body.session_snapshot \
                 FROM runtime_whole_blob_authority AS authority \
                 JOIN runtime_whole_blob_bodies AS body \
                 ON body.blob_sha256 = authority.blob_sha256",
            );
        }
        if table_exists(conn, "runtime_whole_blob_provisional_tails")? {
            documents.push(
                "SELECT tail.session_id, body.session_snapshot \
                 FROM runtime_whole_blob_provisional_tails AS tail \
                 JOIN runtime_whole_blob_bodies AS body \
                 ON body.blob_sha256 = tail.candidate_blob_sha256",
            );
        }
    }
    for sql in documents {
        let mut statement = conn.prepare(sql)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            if document_is_at_envelope(row.get(1)?, envelope) {
                sessions.insert(session_id);
            }
        }
    }
    Ok(sessions)
}

/// [`census_operator_instruction_envelopes`] over a JSONL realm's runtime
/// store, in one read snapshot.
fn census_runtime_store_instruction_envelopes(
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    // No schema preflight: doctor must open future files to report them
    // (module safety contract). An unopenable file is already reported by
    // inspect_database.
    let profile = meerkat_sqlite::ConnectionProfile::ReadOnly;
    let Ok(conn) = meerkat_sqlite::open(db_path, profile) else {
        return;
    };
    match conn.unchecked_transaction() {
        Ok(tx) => {
            census_operator_instruction_envelopes(&tx, db_path, realm, diagnosis);
            census_operator_instruction_late_entries(&tx, db_path, realm, diagnosis);
        }
        Err(err) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_DATABASE_UNREADABLE,
                    format!("cannot begin read-snapshot transaction: {err}"),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
        }
    }
}

/// One Info finding naming the sessions of this database a release without
/// operator instructions refuses.
fn census_operator_instruction_envelopes(
    conn: &Connection,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    let envelope =
        meerkat_core::generated::session_persistence_version_authority::session_envelope_version_for_document(
            true,
        );
    let sessions = match operator_instruction_envelope_sessions(conn) {
        Ok(sessions) => sessions,
        Err(error) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Warning,
                    FINDING_STORAGE_CENSUS_UNMEASURED,
                    format!("could not list the sessions at session envelope {envelope}: {error}"),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
            return;
        }
    };
    if sessions.is_empty() {
        return;
    }
    let listed = sessions
        .iter()
        .take(OPERATOR_INSTRUCTION_ENVELOPE_REPORT_CAP)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let overflow = sessions
        .len()
        .saturating_sub(OPERATOR_INSTRUCTION_ENVELOPE_REPORT_CAP);
    let overflow_note = if overflow > 0 {
        format!(" and {overflow} more")
    } else {
        String::new()
    };
    diagnosis.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_OPERATOR_INSTRUCTION_ENVELOPE,
            format!(
                "{} session(s) at session envelope {envelope}: {listed}{overflow_note}. A \
                 session is written at envelope {envelope} when its document holds \
                 operator-instruction entries (or the recorded instruction state), a rewrite \
                 record that moved an instruction activation row to another offset, or a \
                 retired instruction activation body. A release before 0.9.9 refuses such a \
                 session until a roll-forward: typed at its envelope where it reads a head row \
                 first (a SQLite realm's session heads), and as malformed instruction \
                 activation history where it decodes a whole document (a head-less SQLite \
                 document, a JSONL realm's runtime store) that holds a retired body. The \
                 census reads the realms whose documents are on disk (SQLite realms, and JSONL \
                 realms through runtime.sqlite3); host-store realms keep their documents in \
                 the host's store and are not listed",
                sessions.len()
            ),
        )
        .with_path(db_path.to_path_buf())
        .with_realm(realm),
    );
}

/// The most sessions the finding for an own operator-instruction entry
/// after a conversation row names.
const OPERATOR_INSTRUCTION_LATE_ENTRY_REPORT_CAP: usize = 50;

/// What the store records of the model of a session that
/// [`operator_instruction_entry_after_conversation_sessions`] counts.
///
/// One case answers differently by its source: a session metadata value
/// that names no model. A whole document and a released inline head are
/// read through a lens that cannot tell such a value from an absent key,
/// so they answer [`LateEntrySessionModel::NotRecorded`]. A head that holds
/// its metadata out of line answers [`LateEntrySessionModel::Unreadable`]:
/// the map it commits to is read whole, and a session metadata value
/// without a model is a malformed value there. A session's metadata as the
/// store writes it always names a model, so the case does not arise from
/// the store's own writes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LateEntrySessionModel {
    /// `provider/model`, or the model alone, as the session's metadata names
    /// it.
    Named(String),
    /// The session's metadata names no model. In a whole document and in a
    /// released inline head: no session metadata, or a session metadata
    /// value without a model. In a head that holds its metadata out of line:
    /// the map the head commits to holds no session metadata.
    NotRecorded,
    /// The head row's own bytes do not parse; or the head holds its metadata
    /// out of line and the rows found for it are not the map the head
    /// commits to (in a database without the metadata tables there are
    /// none), or that map's session metadata value names no model. The
    /// census does not guess one.
    Unreadable,
}

impl LateEntrySessionModel {
    /// The label a finding prints for it.
    pub fn label(&self) -> &str {
        match self {
            Self::Named(model) => model,
            Self::NotRecorded => "model not recorded",
            Self::Unreadable => "model unreadable",
        }
    }
}

/// Current records and uncommitted content are counted independently. A
/// session can have a late entry in either or both, under different models.
/// The presence of a provisional document is not a recovery decision.
#[derive(Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LateEntryCensus {
    current: BTreeMap<String, LateEntrySessionModel>,
    provisional: BTreeMap<String, LateEntrySessionModel>,
}

impl LateEntryCensus {
    /// Late entries in current records, including retained runtime boundaries.
    pub fn current(&self) -> &BTreeMap<String, LateEntrySessionModel> {
        &self.current
    }

    /// Late entries in a WholeBlob candidate body or installed provisional
    /// HeadCanonical content. Neither substitutes for the committed record.
    pub fn provisional(&self) -> &BTreeMap<String, LateEntrySessionModel> {
        &self.provisional
    }
}

/// Metadata lens of a session document or of a head row's own map: the model
/// its session metadata names.
#[derive(Deserialize, Default)]
struct SessionModelMetadataLens {
    #[serde(default)]
    session_metadata: Option<SessionModelLens>,
}

/// The value under the session metadata key.
#[derive(Deserialize)]
struct SessionModelLens {
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

impl SessionModelLens {
    /// `provider/model`, or the model alone, where it names one.
    fn label(self) -> Option<String> {
        let model = self.model?;
        Some(match self.provider {
            Some(provider) => format!("{provider}/{model}"),
            None => model,
        })
    }
}

impl SessionModelMetadataLens {
    /// `provider/model`, or the model alone, where the metadata names one.
    fn label(self) -> Option<String> {
        self.session_metadata?.label()
    }
}

/// Head lens: the identity of the out-of-line metadata map the head commits
/// to. A released inline head names none: its row's own map holds its
/// metadata.
#[derive(Deserialize)]
struct HeadMetadataIdentityLens {
    #[serde(default)]
    metadata_identity: Option<meerkat_core::SessionHeadMetadataIdentity>,
}

/// The model a head records.
///
/// A head that names no metadata identity is a released inline head: the
/// model is the one its row's own map names. A head that names one holds
/// its metadata out of line, and the model is read only from the map the
/// head commits to: `current_cells` selects, for a session, each key the
/// physical head holds with its route and value digest and the cell of that
/// value; each cell is admitted through the core's own check (its bytes are
/// canonical and are the value its digest names) and must carry its key's
/// route; and the cells together must rebuild the identity the head names
/// (`SessionHeadMetadataProjection::from_snapshot`, the check the store's
/// own cold load makes). Anything else is [`LateEntrySessionModel::Unreadable`].
fn head_session_model(
    current_cells: Option<&mut rusqlite::Statement<'_>>,
    session_id: &str,
    own_map: &[u8],
    head_json: &[u8],
) -> Result<LateEntrySessionModel, rusqlite::Error> {
    let Ok(head) = serde_json::from_slice::<HeadMetadataIdentityLens>(head_json) else {
        return Ok(LateEntrySessionModel::Unreadable);
    };
    let Some(identity) = head.metadata_identity else {
        return Ok(serde_json::from_slice::<SessionModelMetadataLens>(own_map)
            .ok()
            .and_then(SessionModelMetadataLens::label)
            .map_or(
                LateEntrySessionModel::NotRecorded,
                LateEntrySessionModel::Named,
            ));
    };
    let Some(current_cells) = current_cells else {
        return Ok(LateEntrySessionModel::Unreadable);
    };
    let mut cells = Vec::new();
    let mut rows = current_cells.query(rusqlite::params![session_id])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let held_route: Vec<u8> = row.get(1)?;
        let digest: String = row.get(2)?;
        let cell_route: Option<Vec<u8>> = row.get(3)?;
        let cell_json: Option<JsonColumnBytes> = row.get(4)?;
        let (Some(cell_route), Some(cell_json)) = (cell_route, cell_json) else {
            return Ok(LateEntrySessionModel::Unreadable);
        };
        let Ok(digest) = meerkat_core::SessionHeadMetadataValueDigest::parse(digest) else {
            return Ok(LateEntrySessionModel::Unreadable);
        };
        let Ok(cell) = meerkat_core::SessionHeadMetadataCell::from_canonical_json(
            key,
            meerkat_core::SessionHeadMetadataCellIdentity::new(digest),
            std::sync::Arc::from(cell_json.into_bytes()),
        ) else {
            return Ok(LateEntrySessionModel::Unreadable);
        };
        if cell.key_route().as_slice() != held_route.as_slice()
            || cell.key_route().as_slice() != cell_route.as_slice()
        {
            return Ok(LateEntrySessionModel::Unreadable);
        }
        cells.push(std::sync::Arc::new(cell));
    }
    let Ok(values) = meerkat_core::SessionHeadMetadataProjection::from_snapshot(identity, cells)
        .and_then(|snapshot| snapshot.materialized_values())
    else {
        return Ok(LateEntrySessionModel::Unreadable);
    };
    Ok(
        match values.get(meerkat_core::session::SESSION_METADATA_KEY) {
            None => LateEntrySessionModel::NotRecorded,
            Some(value) => serde_json::from_value::<SessionModelLens>(value.clone())
                .ok()
                .and_then(SessionModelLens::label)
                .map_or(
                    LateEntrySessionModel::Unreadable,
                    LateEntrySessionModel::Named,
                ),
        },
    )
}

#[derive(Clone, Copy)]
enum LateEntryBodySource {
    Inline,
    Committed,
    Provisional,
}

fn whole_blob_row_digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("row-sha256:{:x}", Sha256::digest(bytes))
}

/// A runtime body must name its authority's session; a legacy inline row
/// is selected by its own key and need not carry the runtime's envelope.
#[derive(Deserialize)]
struct LateEntryDocumentLens<'a> {
    #[serde(default, deserialize_with = "present_census_session_id")]
    id: Option<meerkat_core::SessionId>,
    #[serde(borrow)]
    messages: Vec<&'a serde_json::value::RawValue>,
    #[serde(default)]
    metadata: SessionModelMetadataLens,
}

// Legacy inline documents can omit the id. An explicit null is not an id.
fn present_census_session_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<meerkat_core::SessionId>, D::Error> {
    meerkat_core::SessionId::deserialize(deserializer).map(Some)
}

/// Walks one session's rows in order and says whether the session's own
/// operator-instruction entry row stands after a conversation row: the
/// rule `meerkat_core` judges a session's own entry rows by. A conversation
/// row is any row that is not a System row; an entry another session wrote
/// (a fork's copy) is not the session's own. A row that does not decode
/// makes the census incomplete.
#[derive(Default)]
struct LateEntryWalk {
    conversation_seen: bool,
    late: bool,
}

impl LateEntryWalk {
    fn row(&mut self, session_id: &str, message_json: &[u8]) -> Result<(), serde_json::Error> {
        let message = serde_json::from_slice::<Message>(message_json)?;
        self.message(session_id, &message);
        Ok(())
    }

    fn message(&mut self, session_id: &str, message: &Message) {
        let Message::System(system) = message else {
            self.conversation_seen = true;
            return;
        };
        if self.conversation_seen
            && system
                .instruction_entry
                .as_ref()
                .is_some_and(|entry| entry.origin_session_id().to_string() == session_id)
        {
            self.late = true;
        }
    }
}

/// Why [`operator_instruction_entry_after_conversation_sessions`] could not
/// count a database's sessions.
#[derive(Debug)]
#[non_exhaustive]
pub enum LateEntryCensusError {
    /// The database could not be read.
    Sql(rusqlite::Error),
    /// The census could not establish the committed boundary or installed
    /// provisional content, or could not read the rows or document it names.
    /// A missing referenced body, broken strand link or undecodable message
    /// is not an empty transcript. No partial counts are returned.
    UnresolvedLiveRows {
        /// The session whose live rows do not resolve.
        session_id: String,
        /// What does not resolve.
        reason: String,
    },
}

impl std::fmt::Display for LateEntryCensusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sql(error) => error.fmt(f),
            Self::UnresolvedLiveRows { session_id, reason } => write!(
                f,
                "the live rows of session {session_id} cannot be read as the session store \
                 serves them ({reason})"
            ),
        }
    }
}

impl std::error::Error for LateEntryCensusError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sql(error) => Some(error),
            Self::UnresolvedLiveRows { .. } => None,
        }
    }
}

impl From<rusqlite::Error> for LateEntryCensusError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}

/// Why a head's live rows do not resolve, before the session is named.
enum LiveRowsError {
    Sql(rusqlite::Error),
    Unresolved(String),
}

impl From<rusqlite::Error> for LiveRowsError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}

/// One supersession edge of a session's strands, as the session store
/// persists it: the strand holds its splice span and any rows appended past
/// the link's length, and every other row of it is a row of `successor`.
/// `splice` is none for a descriptor the store itself refuses (a negative
/// number, or spans that are not in order).
struct StrandLink {
    successor: String,
    splice: Option<meerkat_core::session_store::StrandSplice>,
}

/// The supersession edges of one session, keyed by the strand that links.
fn session_strand_links(
    links: &mut rusqlite::Statement<'_>,
    session_id: &str,
) -> Result<HashMap<String, StrandLink>, rusqlite::Error> {
    let mut found = HashMap::new();
    let mut rows = links.query(rusqlite::params![session_id])?;
    while let Some(row) = rows.next()? {
        let strand: String = row.get(0)?;
        let successor: String = row.get(1)?;
        let numbers: [i64; 4] = [row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?];
        let splice = match numbers.map(u64::try_from) {
            [
                Ok(strand_len),
                Ok(splice_start),
                Ok(splice_end),
                Ok(successor_end),
            ] => Some(meerkat_core::session_store::StrandSplice {
                strand_len,
                splice_start,
                splice_end,
                successor_end,
            })
            .filter(meerkat_core::session_store::StrandSplice::is_well_formed),
            _ => None,
        };
        found.insert(strand, StrandLink { successor, splice });
    }
    Ok(found)
}

/// Walks the rows `range` that `strand` itself holds, in order, and refuses
/// when the strand does not hold every one of them.
fn walk_own_rows(
    physical: &mut rusqlite::Statement<'_>,
    session_id: &str,
    strand: &str,
    range: std::ops::Range<u64>,
    walk: &mut LateEntryWalk,
) -> Result<(), LiveRowsError> {
    let missing = |found: u64| {
        LiveRowsError::Unresolved(format!(
            "strand {strand} holds {found} of its rows {}..{}",
            range.start, range.end
        ))
    };
    let (Ok(start), Ok(end)) = (i64::try_from(range.start), i64::try_from(range.end)) else {
        return Err(missing(0));
    };
    let mut found = 0_u64;
    let mut rows = physical.query(rusqlite::params![session_id, strand, start, end])?;
    while let Some(row) = rows.next()? {
        let message_json: JsonColumnBytes = row.get(0)?;
        walk.row(session_id, &message_json.into_bytes())
            .map_err(|_| {
                LiveRowsError::Unresolved(format!("strand {strand} has an unreadable message"))
            })?;
        found += 1;
    }
    if found == range.end.saturating_sub(range.start) {
        Ok(())
    } else {
        Err(missing(found))
    }
}

/// Walks the live rows `range` of `strand` as the session store serves
/// them. After a same-session rewrite the head's strand is a linked strand:
/// it holds only its splice span and the rows appended past the link's
/// length, and every other row is a row of the strand it links to
/// (`meerkat_core::session_store::StrandSplice`), so the walk follows the
/// session's edges for the rows the strand does not hold. A session's own
/// entry row that stands outside the last rewrite's splice is read there:
/// from the session's head, never from a kept document. A row a strand
/// should hold but is missing or undecodable, an invalid link, or a chain
/// longer than the session's link count makes the walk fail. The census
/// names the unresolved session instead of returning partial counts.
fn walk_live_rows(
    physical: &mut rusqlite::Statement<'_>,
    session_id: &str,
    strand: &str,
    range: std::ops::Range<u64>,
    links: &HashMap<String, StrandLink>,
    hops: usize,
    walk: &mut LateEntryWalk,
) -> Result<(), LiveRowsError> {
    let Some(link) = links.get(strand) else {
        return walk_own_rows(physical, session_id, strand, range, walk);
    };
    let Some(splice) = link.splice else {
        return Err(LiveRowsError::Unresolved(format!(
            "the link of strand {strand} is not one the store reads"
        )));
    };
    if hops == 0 {
        return Err(LiveRowsError::Unresolved(format!(
            "the links from strand {strand} run through more strands than the session links"
        )));
    }
    let linked_end = range.end.min(splice.strand_len);
    if range.start < linked_end {
        for segment in splice.segments(range.start..linked_end) {
            match segment {
                meerkat_core::session_store::StrandSegment::Retained(span) => {
                    walk_own_rows(physical, session_id, strand, span, walk)?;
                }
                meerkat_core::session_store::StrandSegment::Successor(span) => {
                    walk_live_rows(
                        physical,
                        session_id,
                        &link.successor,
                        span,
                        links,
                        hops - 1,
                        walk,
                    )?;
                }
            }
        }
    }
    let tail_start = range.start.max(splice.strand_len);
    if tail_start < range.end {
        walk_own_rows(physical, session_id, strand, tail_start..range.end, walk)?;
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
fn verified_late_entry_model(session_id: &str, session: &Session) -> Option<LateEntrySessionModel> {
    let mut walk = LateEntryWalk::default();
    for message in session.messages() {
        walk.message(session_id, message);
    }
    walk.late.then(|| {
        match session
            .metadata()
            .get(meerkat_core::session::SESSION_METADATA_KEY)
        {
            None => LateEntrySessionModel::NotRecorded,
            Some(value) => serde_json::from_value::<SessionModelLens>(value.clone())
                .ok()
                .and_then(SessionModelLens::label)
                .map_or(
                    LateEntrySessionModel::Unreadable,
                    LateEntrySessionModel::Named,
                ),
        }
    })
}

/// A read-only count of installed content, not a reconstruction of recovery's
/// run/cursor decision. A catalog entry is never evidence of a transcript or
/// of its model. Validate the store-issued parent and target, then read the
/// same physical head and rows that the store's verifier binds to that token.
#[cfg(feature = "sqlite")]
fn installed_instruction_tail(
    tx: &Transaction<'_>,
    boundary: &meerkat_core::SessionHead,
    runtime_id: &str,
    revision: u64,
    token: &str,
) -> Result<Option<meerkat_core::VerifiedSessionHeadMaterialization>, LateEntryCensusError> {
    use crate::sqlite_store::{
        RewriteDescentVerdict, load_head_canonical_for_runtime_in_txn,
        verify_physical_head_retains_boundary_prefix_for_runtime_in_txn,
        verify_physical_head_rewrite_descent_for_runtime_in_txn,
    };
    use meerkat_core::HeadCanonicalProvisionalTailAuthority as Authority;

    let unresolved = |reason: &str| LateEntryCensusError::UnresolvedLiveRows {
        session_id: boundary.id.to_string(),
        reason: format!("provisional runtime content: {reason}"),
    };
    let mut query = tx.prepare_cached(
        "SELECT authority_version, session_id, base_store_revision, base_committed_head_token,
                physical_store_revision, physical_head_token, run_id, candidate_sequence,
                candidate_message_count, candidate_conversation_digest,
                predecessor_candidate_message_count, predecessor_candidate_conversation_digest,
                predecessor_catalog_json IS NOT NULL, predecessor_compaction_intents_json IS NOT NULL
         FROM runtime_head_canonical_provisional_tails WHERE runtime_id = ?1",
    )?;
    let mut rows = query.query([runtime_id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let id: String = row.get(1)?;
    let run: String = row.get(6)?;
    if row.get::<_, i64>(0)? != i64::from(Authority::VERSION) || id != boundary.id.to_string() {
        return Err(unresolved(
            "the intent does not name this session and format",
        ));
    }
    let authority = Authority::issued(
        boundary.id.clone(),
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        uuid::Uuid::parse_str(&run)
            .map(meerkat_core::lifecycle::RunId::from_uuid)
            .map_err(|_| unresolved("the intent has no valid run id"))?,
        row.get(7)?,
    )
    .map_err(|_| unresolved("the intent has no exact base and target"))?;
    if authority.base_store_revision() != revision || authority.base_committed_head_token() != token
    {
        return Err(unresolved(
            "the intent does not extend this committed boundary",
        ));
    }
    let count: u64 = row.get(8)?;
    let digest: String = row.get(9)?;
    let predecessor = match (
        row.get::<_, Option<u64>>(10)?,
        row.get::<_, Option<String>>(11)?,
        row.get::<_, bool>(12)?,
        row.get::<_, bool>(13)?,
    ) {
        (None, None, false, false) => None,
        (Some(n), Some(d), true, true) if !d.is_empty() => Some((n, d)),
        _ => return Err(unresolved("incomplete predecessor projection")),
    };
    let (physical, physical_token) = load_head_canonical_for_runtime_in_txn(tx, &boundary.id)
        .map_err(|_| unresolved("the physical head and token do not verify"))?
        .ok_or_else(|| unresolved("the physical head is missing"))?;
    let applied = physical_token == authority.physical_head_token();
    if !applied && authority.candidate_sequence() == 1 {
        // The first intent can precede its physical write. There is no
        // candidate transcript to count in that interval.
        return if &physical == boundary && physical_token == token {
            Ok(None)
        } else {
            Err(unresolved(
                "the first unapplied intent has a divergent physical head",
            ))
        };
    }
    let (expected_count, expected_digest) = if applied {
        (count, digest)
    } else {
        // An unapplied later intent can leave the preceding checkpoint
        // installed. Never borrow the new intent's transcript or model.
        if physical_token == token {
            return Err(unresolved("no installed predecessor"));
        }
        predecessor.ok_or_else(|| unresolved("the unapplied intent names no predecessor"))?
    };
    if physical.message_count != expected_count || physical.head_revision != expected_digest {
        return Err(unresolved(
            "the installed transcript differs from its count or digest",
        ));
    }
    if applied && physical.rewrite_count > boundary.rewrite_count {
        let (verified, descent) =
            verify_physical_head_rewrite_descent_for_runtime_in_txn(tx, boundary, &physical)
                .map_err(|_| unresolved("the rewritten physical transcript does not verify"))?
                .into_parts();
        match descent {
            RewriteDescentVerdict::Proven { .. } => Ok(Some(verified)),
            RewriteDescentVerdict::Unproven { .. } => {
                Err(unresolved("rewrite descent is unproven"))
            }
        }
    } else {
        verify_physical_head_retains_boundary_prefix_for_runtime_in_txn(tx, boundary, &physical)
            .map(Some)
            .map_err(|_| unresolved("the installed transcript does not retain its boundary"))
    }
}

#[cfg(feature = "sqlite")]
fn committed_instruction_boundaries(
    tx: &Transaction<'_>,
    envelope: u32,
    census: &mut LateEntryCensus,
) -> Result<(), LateEntryCensusError> {
    let tails = table_exists(tx, "runtime_head_canonical_provisional_tails")?;
    let mut statement = tx.prepare(
        "SELECT session_id, runtime_id, authority_version, store_revision,
                boundary_head_json, committed_head_token FROM runtime_session_authority ORDER BY session_id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let unreadable = |reason: &str| LateEntryCensusError::UnresolvedLiveRows {
            session_id: session_id.clone(),
            reason: format!("committed runtime boundary: {reason}"),
        };
        let runtime_id: String = row.get(1)?;
        let version: i64 = row.get(2)?;
        let revision: u64 = row.get(3)?;
        let bytes: JsonColumnBytes = row.get(4)?;
        let token: String = row.get(5)?;
        let head: meerkat_core::SessionHead = serde_json::from_slice(&bytes.into_bytes())
            .map_err(|_| unreadable("the stored head cannot be decoded"))?;
        if version != 1
            || revision == 0
            || runtime_id != format!("rt:session:{session_id}")
            || head.id.to_string() != session_id
            || head
                .message_row_prefix
                .as_ref()
                .map(|prefix| prefix.row_count())
                != Some(head.message_count)
            || head.rewrite_prefix.occurrence_count() != head.rewrite_count
            || meerkat_core::session_head_cas_token(&head).ok().as_ref() != Some(&token)
        {
            return Err(unreadable(
                "the authority record does not identify this exact head",
            ));
        }
        if head.version >= envelope {
            let verified =
                crate::sqlite_store::verify_runtime_boundary_head_canonical_in_txn(tx, &head)
                    .map_err(|_| {
                        unreadable("the retained transcript or its metadata does not verify")
                    })?;
            if let Some(model) = verified_late_entry_model(&session_id, verified.session()) {
                census.current.insert(session_id.clone(), model);
            }
        }
        // Do not skip the candidate when the committed head predates the
        // instruction envelope: the provisional write may introduce it.
        if tails
            && let Some(verified) =
                installed_instruction_tail(tx, &head, &runtime_id, revision, &token)?
            && let Some(model) = verified_late_entry_model(&session_id, verified.session())
        {
            census.provisional.insert(session_id, model);
        }
    }
    Ok(())
}

#[cfg(not(feature = "sqlite"))]
fn committed_instruction_boundaries(
    tx: &Transaction<'_>,
    _envelope: u32,
    _census: &mut LateEntryCensus,
) -> Result<(), LateEntryCensusError> {
    if let Some(session_id) = tx
        .query_row(
            "SELECT session_id FROM runtime_session_authority ORDER BY session_id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?
    {
        return Err(LateEntryCensusError::UnresolvedLiveRows {
            session_id,
            reason: "reading runtime boundaries requires the sqlite store feature".into(),
        });
    }
    Ok(())
}

/// The sessions of one database whose stored transcript holds the session's
/// own operator-instruction entry row after a conversation row, each with
/// the model its head or document records ([`LateEntrySessionModel`]; for a
/// head, the map the head commits to and no other): the
/// census behind
/// [`FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION`], over a
/// connection the caller opened read-only (inside one read transaction, so
/// the sources below are read from one snapshot). It reads a session
/// store's head-canonical sessions at the operator-instruction envelope or
/// later by their live rows as the session store serves them (the head's
/// strand, through the session's strand links for the rows a rewrite left
/// on another strand), its head-less documents,
/// and a runtime store's WholeBlob documents (each session's committed
/// body, and the candidate body of a run's provisional tail); a source
/// whose table the database does not hold is skipped. A session is counted
/// from its current record: a kept document is counted only for a session
/// that has no current record and no authority row. A runtime with a
/// committed head is counted by that boundary and its verified metadata;
/// installed provisional content is reported separately, never as the
/// current boundary or a decision to adopt the candidate. A kept WholeBlob
/// is not a substitute. A build without the `sqlite` store feature cannot
/// verify runtime boundaries. A head whose live rows do not resolve is not
/// left out: the census answers [`LateEntryCensusError::UnresolvedLiveRows`]
/// for the database and names the session. It only reads.
pub fn operator_instruction_entry_after_conversation_sessions(
    conn: &Transaction<'_>,
) -> Result<LateEntryCensus, LateEntryCensusError> {
    let envelope =
        meerkat_core::generated::session_persistence_version_authority::session_envelope_version_for_document(
            true,
        );
    let mut sessions = LateEntryCensus::default();
    let heads = table_exists(conn, "session_heads")?;
    let head_authority = table_exists(conn, "runtime_session_authority")?;
    if table_exists(conn, "runtime_head_canonical_provisional_tails")? {
        let orphan = if head_authority {
            "SELECT tail.session_id FROM runtime_head_canonical_provisional_tails AS tail
             WHERE NOT EXISTS (SELECT 1 FROM runtime_session_authority AS parent
                               WHERE parent.runtime_id = tail.runtime_id AND parent.session_id = tail.session_id)
             LIMIT 1"
        } else {
            "SELECT session_id FROM runtime_head_canonical_provisional_tails LIMIT 1"
        };
        if let Some(session_id) = conn.query_row(orphan, [], |row| row.get(0)).optional()? {
            return Err(LateEntryCensusError::UnresolvedLiveRows {
                session_id,
                reason: "provisional runtime content has no committed owner".into(),
            });
        }
    }
    if head_authority {
        committed_instruction_boundaries(conn, envelope, &mut sessions)?;
    }
    if heads {
        let unowned = if head_authority {
            " AND NOT EXISTS (SELECT 1 FROM runtime_session_authority AS committed \
             WHERE committed.session_id = session_heads.session_id)"
        } else {
            ""
        };
        let mut head_rows = conn.prepare(&format!(
            "SELECT session_id, strand, message_count, metadata_json, head_json \
             FROM session_heads WHERE version >= ?1{unowned} ORDER BY session_id"
        ))?;
        // The keys the physical head holds, each with its route, its value's
        // digest and the cell of that value (NULL where no cell holds it). A
        // database from before these tables holds inline heads only.
        let mut current_cells = if table_exists(conn, "session_head_metadata_current")?
            && table_exists(conn, "session_head_metadata_cells")?
        {
            Some(conn.prepare(
                "SELECT held.metadata_key, held.key_route, held.exact_value_digest, \
                 cell.key_route, cell.metadata_json \
                 FROM session_head_metadata_current AS held \
                 LEFT JOIN session_head_metadata_cells AS cell \
                 ON cell.session_id = held.session_id \
                 AND cell.metadata_key = held.metadata_key \
                 AND cell.exact_value_digest = held.exact_value_digest \
                 WHERE held.session_id = ?1 ORDER BY held.metadata_key",
            )?)
        } else {
            None
        };
        // The rows a strand itself holds in a span, and the session's strand
        // links: a head's live rows are read as the session store serves
        // them, not only where the head's own strand holds them.
        let mut own_rows = conn.prepare(
            "SELECT message_json FROM session_strand_messages \
             WHERE session_id = ?1 AND strand = ?2 AND seq >= ?3 AND seq < ?4 ORDER BY seq",
        )?;
        let mut strand_links = if table_exists(conn, "session_strand_links")? {
            Some(conn.prepare(
                "SELECT strand, successor, strand_len, splice_start, splice_end, successor_end \
                 FROM session_strand_links WHERE session_id = ?1",
            )?)
        } else {
            None
        };
        let mut rows = head_rows.query(rusqlite::params![i64::from(envelope)])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let strand: String = row.get(1)?;
            let message_count: i64 = row.get(2)?;
            let metadata: JsonColumnBytes = row.get(3)?;
            let head_json: JsonColumnBytes = row.get(4)?;
            let links = match strand_links.as_mut() {
                Some(links) => session_strand_links(links, &session_id)?,
                None => HashMap::new(),
            };
            let mut walk = LateEntryWalk::default();
            match walk_live_rows(
                &mut own_rows,
                &session_id,
                &strand,
                0..u64::try_from(message_count).map_err(|_| {
                    LateEntryCensusError::UnresolvedLiveRows {
                        session_id: session_id.clone(),
                        reason: "negative head row count".to_string(),
                    }
                })?,
                &links,
                links.len(),
                &mut walk,
            ) {
                Ok(()) => {}
                Err(LiveRowsError::Sql(error)) => return Err(error.into()),
                Err(LiveRowsError::Unresolved(reason)) => {
                    return Err(LateEntryCensusError::UnresolvedLiveRows { session_id, reason });
                }
            }
            if walk.late {
                let model = head_session_model(
                    current_cells.as_mut(),
                    &session_id,
                    &metadata.into_bytes(),
                    &head_json.into_bytes(),
                )?;
                sessions.current.insert(session_id, model);
            }
        }
    }
    // A kept document is counted only for a session that has no current
    // record and no authority row. After a runtime's activation its WholeBlob
    // body stays in the file as the copy of the moment of activation: the
    // session's current record is then its head (which a later compaction
    // can leave without any late entry), and a runtime that holds
    // head-canonical authority has only a kept copy even where the head is
    // gone. So a WholeBlob document is read only for a session without a row
    // in `session_heads` and without a row in `runtime_session_authority`,
    // each where the database holds the table: a store not yet converted.
    let current_documents_only = |alias: &str| {
        let without =
            |table: &str| format!("{alias}.session_id NOT IN (SELECT session_id FROM {table})");
        match (heads, head_authority) {
            (true, true) => format!(
                " WHERE {} AND {}",
                without("session_heads"),
                without("runtime_session_authority")
            ),
            (true, false) => format!(" WHERE {}", without("session_heads")),
            (false, true) => format!(" WHERE {}", without("runtime_session_authority")),
            (false, false) => String::new(),
        }
    };
    use LateEntryBodySource::{Committed, Inline, Provisional};
    let committed_blobs = table_exists(conn, "runtime_whole_blob_authority")?;
    let mut documents = Vec::new();
    if table_exists(conn, "sessions")? {
        let mut inline_only = current_documents_only("doc");
        if committed_blobs {
            // The owner, not the presence or readability of its body, retires
            // the inline copy. A provisional tail alone does not retire it.
            inline_only.push_str(if inline_only.is_empty() {
                " WHERE "
            } else {
                " AND "
            });
            inline_only.push_str(
                "doc.session_id NOT IN (SELECT session_id FROM runtime_whole_blob_authority \
                 WHERE session_id IS NOT NULL)",
            );
        }
        documents.push((Inline, format!(
            "SELECT doc.session_id, doc.session_json, doc.message_count FROM sessions AS doc{inline_only} ORDER BY doc.session_id"
        )));
    }
    let bodies = table_exists(conn, "runtime_whole_blob_bodies")?;
    for (table, digest, source, present) in [
        (
            "runtime_whole_blob_authority",
            "blob_sha256",
            Committed,
            committed_blobs,
        ),
        (
            "runtime_whole_blob_provisional_tails",
            "candidate_blob_sha256",
            Provisional,
            table_exists(conn, "runtime_whole_blob_provisional_tails")?,
        ),
    ] {
        if present {
            // Start with the references, not the available bodies. A missing
            // body (or body table) leaves an unresolved reference, not zero.
            let snapshot = if bodies {
                format!(
                    "(SELECT body.session_snapshot FROM runtime_whole_blob_bodies AS body \
                         WHERE body.blob_sha256 = owner.{digest})"
                )
            } else {
                "NULL".to_owned()
            };
            documents.push((
                source,
                format!(
                    "SELECT owner.session_id, {snapshot}, owner.{digest} FROM {table} AS owner{}",
                    current_documents_only("owner")
                ),
            ));
        }
    }
    for (source, sql) in documents {
        let mut statement = conn.prepare(&sql)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let unresolved = |reason: &str| LateEntryCensusError::UnresolvedLiveRows {
                session_id: session_id.clone(),
                reason: reason.to_owned(),
            };
            let document = row
                .get::<_, Option<JsonColumnBytes>>(1)?
                .ok_or_else(|| unresolved("the referenced document is missing"))?
                .into_bytes();
            if !matches!(source, Inline) {
                let expected: String = row.get(2)?;
                if whole_blob_row_digest(&document) != expected {
                    return Err(unresolved(
                        "the referenced body's digest differs from its authority",
                    ));
                }
            }
            let lens = serde_json::from_slice::<LateEntryDocumentLens<'_>>(&document)
                .map_err(|_| unresolved("the referenced document cannot be decoded"))?;
            let owner_matches = match &lens.id {
                Some(id) => id.to_string() == session_id,
                None => matches!(source, Inline),
            };
            if !owner_matches {
                return Err(unresolved(
                    "the referenced body does not name its authority's session",
                ));
            }
            if matches!(source, Inline) {
                let recorded: i64 = row.get(2)?;
                if usize::try_from(recorded).ok() != Some(lens.messages.len()) {
                    return Err(unresolved(
                        "the inline message count differs from the stored row",
                    ));
                }
            }
            let mut walk = LateEntryWalk::default();
            for message in &lens.messages {
                walk.row(&session_id, message.get().as_bytes())
                    .map_err(|_| unresolved("a document message cannot be decoded"))?;
            }
            if walk.late {
                let model = lens.metadata.label().map_or(
                    LateEntrySessionModel::NotRecorded,
                    LateEntrySessionModel::Named,
                );
                let models = match source {
                    Provisional => &mut sessions.provisional,
                    Inline | Committed => &mut sessions.current,
                };
                models
                    .entry(session_id)
                    .and_modify(|known: &mut LateEntrySessionModel| {
                        if !matches!(known, LateEntrySessionModel::Named(_)) {
                            known.clone_from(&model);
                        }
                    })
                    .or_insert(model);
            }
        }
    }
    Ok(sessions)
}

/// One Info finding counting the sessions of this database that hold their
/// own operator-instruction entry after a conversation row.
fn census_operator_instruction_late_entries(
    conn: &Transaction<'_>,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    let sessions = match operator_instruction_entry_after_conversation_sessions(conn) {
        Ok(sessions) => sessions,
        Err(error) => {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Warning,
                    FINDING_STORAGE_CENSUS_UNMEASURED,
                    format!(
                        "could not count the sessions that hold their own operator-instruction \
                         entry after a conversation row: {error}"
                    ),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(realm),
            );
            return;
        }
    };
    if sessions.current.is_empty() && sessions.provisional.is_empty() {
        return;
    }
    let mut descriptions = Vec::new();
    if !sessions.current.is_empty() {
        let (by_model, listed) = late_entry_group_description(&sessions.current);
        descriptions.push(format!(
            "{} session(s) hold their own operator-instruction entry after a conversation row ({by_model}): {listed}.",
            sessions.current.len()
        ));
    }
    if !sessions.provisional.is_empty() {
        let (by_model, listed) = late_entry_group_description(&sessions.provisional);
        descriptions.push(format!(
            "{} session(s) have provisional content with their own operator-instruction entry after a conversation row ({by_model}): {listed}. This is not a committed boundary. Its model matters if recovery adopts that content; a session may also appear in the current group.",
            sessions.provisional.len()
        ));
    }
    diagnosis.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
            format!(
                "{} Core 0.9.19 reads the stored entry but refuses to build the resumed \
                 session's request if the target binding cannot carry it after the conversation: \
                 \"cannot represent the operator-instruction entries already applied in session\". \
                 The recorded model name alone does not establish that binding's capabilities: \
                 check `supports_mid_conversation_system_messages` and the backend the binding \
                 can select. This census cannot tell which resumes would be refused. Counts per \
                 model cover all matches, not just the listed sessions. The census covers SQLite \
                 realms and JSONL realms through runtime.sqlite3, not documents in a host store.",
                descriptions.join(" ")
            ),
        )
        .with_path(db_path.to_path_buf())
        .with_realm(realm),
    );
}

fn late_entry_group_description(
    sessions: &BTreeMap<String, LateEntrySessionModel>,
) -> (String, String) {
    let listed = sessions
        .iter()
        .take(OPERATOR_INSTRUCTION_LATE_ENTRY_REPORT_CAP)
        .map(|(session_id, model)| match model {
            LateEntrySessionModel::Named(model) => format!("{session_id} (model {model})"),
            unnamed => format!("{session_id} ({})", unnamed.label()),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let overflow = sessions
        .len()
        .saturating_sub(OPERATOR_INSTRUCTION_LATE_ENTRY_REPORT_CAP);
    let overflow_note = if overflow > 0 {
        format!(" and {overflow} more")
    } else {
        String::new()
    };
    // The count per model over every session, not only the listed ones: the
    // list is capped and ordered by session id, so its models alone could
    // leave out a model that only later sessions run on.
    let mut by_model = BTreeMap::<&str, usize>::new();
    for model in sessions.values() {
        *by_model.entry(model.label()).or_insert(0) += 1;
    }
    let by_model = by_model
        .iter()
        .map(|(model, count)| format!("{model}: {count}"))
        .collect::<Vec<_>>()
        .join(", ");
    (by_model, format!("{listed}{overflow_note}"))
}

/// Head rows: the classification key (live strand + prefix length) and the
/// head row's own durable bytes.
fn census_head_rows(
    conn: &Connection,
    sessions: &mut BTreeMap<String, SessionFootprint>,
    gaps: &mut CensusGaps,
) -> Result<(), rusqlite::Error> {
    if !table_exists(conn, "session_heads")? {
        return Ok(());
    }
    let mut statement = conn.prepare(
        "SELECT session_id, strand, message_count, \
         LENGTH(CAST(head_json AS BLOB)), LENGTH(CAST(metadata_json AS BLOB)) \
         FROM session_heads ORDER BY session_id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let strand: Option<String> = row.get(1)?;
        let message_count = measured_u64(row.get(2)?);
        let head_json = measured_u64(row.get(3)?);
        let metadata_json = measured_u64(row.get(4)?);
        let footprint = sessions.entry(session_id).or_default();
        match (strand, message_count) {
            (Some(strand), Some(message_count)) => {
                footprint.head = Some(HeadKey {
                    strand,
                    message_count,
                });
            }
            _ => {
                footprint.unmeasured = true;
                gaps.rows += 1;
            }
        }
        match (head_json, metadata_json) {
            (Some(head_json), Some(metadata_json)) => {
                footprint.head_bytes = head_json.saturating_add(metadata_json);
            }
            _ => {
                footprint.unmeasured = true;
                gaps.rows += 1;
            }
        }
    }
    Ok(())
}

/// Strand rows: the durable transcript pool, split per session into the live
/// head-strand prefix and the retained copies every rewrite adds.
fn census_strand_rows(
    conn: &Connection,
    sessions: &mut BTreeMap<String, SessionFootprint>,
    pool: &mut StrandPoolCensus,
    gaps: &mut CensusGaps,
) -> Result<(), rusqlite::Error> {
    if !table_exists(conn, "session_strand_messages")? {
        return Ok(());
    }
    // Grouped by (session, strand) so distinct strands are counted by
    // transition instead of a per-session set.
    let mut statement = conn.prepare(
        "SELECT session_id, strand, seq, LENGTH(CAST(message_json AS BLOB)) \
         FROM session_strand_messages ORDER BY session_id, strand, seq",
    )?;
    let mut rows = statement.query([])?;
    let mut current_session: Option<String> = None;
    let mut current_strand: Option<String> = None;
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let strand: String = row.get(1)?;
        let seq = measured_u64(row.get(2)?);
        let bytes = measured_u64(row.get(3)?);
        let (Some(seq), Some(bytes)) = (seq, bytes) else {
            sessions.entry(session_id).or_default().unmeasured = true;
            gaps.rows += 1;
            continue;
        };
        if current_session.as_ref() != Some(&session_id) {
            pool.sessions += 1;
            current_session = Some(session_id.clone());
            current_strand = None;
        }
        if current_strand.as_ref() != Some(&strand) {
            sessions.entry(session_id.clone()).or_default().strands += 1;
            current_strand = Some(strand.clone());
        }
        let footprint = sessions.entry(session_id).or_default();
        footprint.strand_bytes = footprint.strand_bytes.saturating_add(bytes);
        pool.rows += 1;
        pool.bytes = pool.bytes.saturating_add(bytes);
        match &footprint.head {
            Some(head) if head.strand == strand && seq < head.message_count => {
                footprint.live_strand_bytes = footprint.live_strand_bytes.saturating_add(bytes);
                pool.live_rows += 1;
                pool.live_bytes = pool.live_bytes.saturating_add(bytes);
            }
            Some(_) => {
                pool.retained_rows += 1;
                pool.retained_bytes = pool.retained_bytes.saturating_add(bytes);
            }
            None => {
                footprint.headless_strand_rows += 1;
                pool.unclassified_rows += 1;
                pool.unclassified_bytes = pool.unclassified_bytes.saturating_add(bytes);
            }
        }
    }
    Ok(())
}

/// Supersession links: strands that keep only their divergent span and
/// resolve the rest through a successor.
///
/// Censused for two reasons. A strand whose span was spliced away entirely
/// owns no `session_strand_messages` row, so without this pass it would
/// vanish from the retained-revision count; and a pool nobody counts is a
/// pool the report would implicitly claim does not exist.
fn census_strand_links(
    conn: &Connection,
    sessions: &mut BTreeMap<String, SessionFootprint>,
    pool: &mut StrandPoolCensus,
) -> Result<(), rusqlite::Error> {
    if !table_exists(conn, "session_strand_links")? {
        return Ok(());
    }
    // A link whose strand still owns physical rows was already counted by the
    // strand pass; only the fully spliced-away strands are added here.
    let probe_sql = "SELECT 1 FROM session_strand_messages \
                     WHERE session_id = ?1 AND strand = ?2 LIMIT 1";
    let mut materialized = if table_exists(conn, "session_strand_messages")? {
        Some(conn.prepare(probe_sql)?)
    } else {
        None
    };
    let mut statement = conn.prepare(
        "SELECT session_id, strand FROM session_strand_links ORDER BY session_id, strand",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let strand: String = row.get(1)?;
        let has_rows = match materialized.as_mut() {
            Some(probe) => probe.exists(rusqlite::params![session_id, strand])?,
            None => false,
        };
        pool.links += 1;
        if !has_rows {
            sessions.entry(session_id).or_default().strands += 1;
        }
    }
    Ok(())
}

/// Rewrite commit rows (the adopted-commit ledger, not the bodies).
fn census_rewrite_rows(
    conn: &Connection,
    sessions: &mut BTreeMap<String, SessionFootprint>,
    gaps: &mut CensusGaps,
) -> Result<(), rusqlite::Error> {
    if !table_exists(conn, "session_rewrites")? {
        return Ok(());
    }
    let mut statement = conn.prepare(
        "SELECT session_id, LENGTH(CAST(commit_json AS BLOB)) FROM session_rewrites \
         ORDER BY session_id, rewrite_idx",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let bytes = measured_u64(row.get(1)?);
        let footprint = sessions.entry(session_id).or_default();
        footprint.rewrite_rows += 1;
        match bytes {
            Some(bytes) => footprint.rewrite_bytes = footprint.rewrite_bytes.saturating_add(bytes),
            None => {
                footprint.unmeasured = true;
                gaps.rows += 1;
            }
        }
    }
    Ok(())
}

/// Head metadata sidecar rows. Only row counts and SQLite-reported JSON byte
/// lengths are read; cells and state identities are never selected or parsed.
fn census_head_metadata_rows(
    conn: &Connection,
    sessions: &mut BTreeMap<String, SessionFootprint>,
    pool: &mut HeadMetadataPoolCensus,
    gaps: &mut CensusGaps,
) -> Result<(), rusqlite::Error> {
    if table_exists(conn, "session_head_metadata_cells")? {
        let mut statement = conn.prepare(
            "SELECT session_id, LENGTH(CAST(metadata_json AS BLOB)) \
             FROM session_head_metadata_cells \
             ORDER BY session_id, metadata_key, exact_value_digest",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let bytes = measured_u64(row.get(1)?);
            let footprint = sessions.entry(session_id).or_default();
            pool.cell_rows += 1;
            match bytes {
                Some(bytes) => {
                    pool.cell_bytes = pool.cell_bytes.saturating_add(bytes);
                    footprint.head_metadata_bytes =
                        footprint.head_metadata_bytes.saturating_add(bytes);
                }
                None => {
                    footprint.unmeasured = true;
                    gaps.rows += 1;
                }
            }
        }
    }
    if table_exists(conn, "session_head_metadata_current")? {
        pool.current_rows = match measured_u64(Some(conn.query_row(
            "SELECT COUNT(*) FROM session_head_metadata_current",
            [],
            |row| row.get(0),
        )?)) {
            Some(count) => count,
            None => {
                gaps.rows += 1;
                0
            }
        };
    }
    if table_exists(conn, "session_head_metadata_states")? {
        let mut statement = conn.prepare(
            "SELECT session_id, LENGTH(CAST(identity_json AS BLOB)) \
             FROM session_head_metadata_states ORDER BY session_id, state_id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let bytes = measured_u64(row.get(1)?);
            let footprint = sessions.entry(session_id).or_default();
            pool.state_rows += 1;
            match bytes {
                Some(bytes) => {
                    pool.state_identity_bytes = pool.state_identity_bytes.saturating_add(bytes);
                    footprint.head_metadata_bytes =
                        footprint.head_metadata_bytes.saturating_add(bytes);
                }
                None => {
                    footprint.unmeasured = true;
                    gaps.rows += 1;
                }
            }
        }
    }
    if table_exists(conn, "session_head_metadata_state_deltas")? {
        pool.delta_rows = match measured_u64(Some(conn.query_row(
            "SELECT COUNT(*) FROM session_head_metadata_state_deltas",
            [],
            |row| row.get(0),
        )?)) {
            Some(count) => count,
            None => {
                gaps.rows += 1;
                0
            }
        };
    }
    if table_exists(conn, "session_head_metadata_refs")? {
        let mut statement = conn.prepare(
            "SELECT owner, COUNT(*) FROM session_head_metadata_refs \
             GROUP BY owner ORDER BY owner",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let owner: String = row.get(0)?;
            let Some(count) = measured_u64(row.get(1)?) else {
                gaps.rows += 1;
                continue;
            };
            match owner.as_str() {
                "physical_head" => pool.physical_refs = count,
                "runtime_boundary" => pool.runtime_refs = count,
                _ => pool.unknown_refs = pool.unknown_refs.saturating_add(count),
            }
        }
    }
    if table_exists(conn, "session_head_metadata_head_lineage")? {
        pool.lineage_rows = match measured_u64(Some(conn.query_row(
            "SELECT COUNT(*) FROM session_head_metadata_head_lineage",
            [],
            |row| row.get(0),
        )?)) {
            Some(count) => count,
            None => {
                gaps.rows += 1;
                0
            }
        };
    }
    Ok(())
}

/// Blob rows: the stored byte length of every `sessions.session_json` (a
/// frozen archive when a head row exists), plus a raw-JSON measurement of
/// the live-vs-retained split for inline WholeBlob documents that have no
/// head row.
fn census_blob_rows(
    conn: &Connection,
    sessions: &mut BTreeMap<String, SessionFootprint>,
    archives: &mut FrozenArchiveCensus,
    gaps: &mut CensusGaps,
) -> Result<(), rusqlite::Error> {
    if !table_exists(conn, "sessions")? {
        return Ok(());
    }
    {
        let mut statement = conn.prepare(
            "SELECT session_id, LENGTH(CAST(session_json AS BLOB)) FROM sessions \
             ORDER BY session_id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let bytes = measured_u64(row.get(1)?);
            let footprint = sessions.entry(session_id).or_default();
            let Some(bytes) = bytes else {
                footprint.unmeasured = true;
                gaps.rows += 1;
                continue;
            };
            footprint.blob_bytes = footprint.blob_bytes.saturating_add(bytes);
            if footprint.head_canonical() {
                archives.sessions += 1;
                archives.bytes = archives.bytes.saturating_add(bytes);
            }
        }
    }
    // Payloads are fetched only for the head-less rows: an archived document
    // is bytes to count, never bytes to read (the store does not read them
    // either).
    let sql = if table_exists(conn, "session_heads")? {
        "SELECT session_id, session_json FROM sessions \
         WHERE session_id NOT IN (SELECT session_id FROM session_heads) ORDER BY session_id"
    } else {
        "SELECT session_id, session_json FROM sessions ORDER BY session_id"
    };
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let document: JsonColumnBytes = row.get(1)?;
        let footprint = sessions.entry(session_id).or_default();
        match measure_inline_document(&document.into_bytes()) {
            Some(measured) => {
                footprint.inline_live_bytes = measured.live_bytes;
                footprint.inline_graph_anchor_bytes = measured.graph_anchor_bytes;
                footprint.inline_graph_edge_bytes = measured.graph_edge_bytes;
                footprint.inline_graph_edges = measured.graph_edges;
                footprint.inline_graph_bytes = measured.graph_bytes;
                footprint.inline_released_revision_bodies = measured.released_revision_bodies;
                footprint.inline_released_commits = measured.released_commits;
                footprint.inline_graph_kind = measured.graph_kind;
            }
            None => {
                footprint.unmeasured = true;
                gaps.documents += 1;
            }
        }
    }
    archives.legacy_runtime_snapshots = legacy_runtime_snapshot_rows(conn)?;
    Ok(())
}

/// Rows in the retired `runtime_session_snapshots` table sharing this
/// database file. They are measured as frozen storage only; supported
/// runtimes no longer read them.
fn legacy_runtime_snapshot_rows(conn: &Connection) -> Result<u64, rusqlite::Error> {
    if !table_exists(conn, "runtime_session_snapshots")? {
        return Ok(0);
    }
    let mut statement = conn.prepare("SELECT COUNT(*) FROM runtime_session_snapshots")?;
    let count: i64 = statement.query_row([], |row| row.get(0))?;
    Ok(measured_u64(Some(count)).unwrap_or(0))
}

/// What an inline WholeBlob document holds, measured from its raw stored
/// bytes.
struct InlineDocumentMeasurement {
    live_bytes: u64,
    graph_anchor_bytes: u64,
    graph_edge_bytes: u64,
    graph_edges: u64,
    graph_bytes: u64,
    released_revision_bodies: u64,
    released_commits: u64,
    graph_kind: Option<InlineGraphKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineGraphKind {
    Compact,
    Released0810,
}

/// Doctor's raw lens over a persisted session document: the live transcript
/// array and the inline transcript-history graph.
///
/// Deliberately not a typed [`meerkat_core::Session`] decode — the census must
/// measure the bytes the disk holds (a typed round-trip would report the bytes
/// this binary *would* write), and it must keep measuring documents that a
/// future envelope change makes typed-undecodable.
#[derive(Deserialize)]
struct InlineDocumentLens<'a> {
    #[serde(borrow)]
    messages: &'a serde_json::value::RawValue,
    #[serde(borrow, default)]
    metadata: BTreeMap<String, &'a serde_json::value::RawValue>,
}

/// Format discriminator only. Doctor selects an exact physical lens from this
/// field; an unknown current/future value is unmeasurable rather than silently
/// interpreted as released 0.8.10.
#[derive(Deserialize)]
struct InlineHistoryFormatLens<'a> {
    #[serde(borrow, default)]
    format: Option<&'a str>,
}

/// Current compact graph lens. Raw references preserve exact stored byte
/// lengths and never materialize the anchor or edge message bodies.
#[derive(Deserialize)]
struct CompactInlineHistoryLens<'a> {
    #[serde(borrow)]
    anchor: &'a serde_json::value::RawValue,
    #[serde(borrow)]
    edges: Vec<&'a serde_json::value::RawValue>,
}

/// Exact released-0.8.10 graph lens. This is the only supported predecessor
/// format and is counted as the full-body representation it physically is.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Released0810InlineHistoryLens<'a> {
    #[serde(borrow, rename = "head")]
    _released_head: &'a str,
    #[serde(borrow, default, rename = "commits")]
    released_commit_rows: Vec<&'a serde_json::value::RawValue>,
    #[serde(borrow, default, rename = "revisions")]
    released_revision_rows: Vec<&'a serde_json::value::RawValue>,
    #[serde(default, rename = "digest_format")]
    _released_digest_format: u32,
    #[serde(borrow, default, rename = "replay_cursor")]
    _released_replay_cursor: Option<&'a serde_json::value::RawValue>,
}

fn measure_inline_history(
    value: &serde_json::value::RawValue,
) -> Option<InlineDocumentMeasurement> {
    let raw = value.get();
    let format: InlineHistoryFormatLens<'_> = serde_json::from_str(raw).ok()?;
    match format.format {
        Some(TRANSCRIPT_HISTORY_FORMAT_CURRENT) => {
            let graph: CompactInlineHistoryLens<'_> = serde_json::from_str(raw).ok()?;
            Some(InlineDocumentMeasurement {
                live_bytes: 0,
                graph_anchor_bytes: graph.anchor.get().len() as u64,
                graph_edge_bytes: graph.edges.iter().map(|edge| edge.get().len() as u64).sum(),
                graph_edges: graph.edges.len() as u64,
                graph_bytes: raw.len() as u64,
                released_revision_bodies: 0,
                released_commits: 0,
                graph_kind: Some(InlineGraphKind::Compact),
            })
        }
        Some(_) => None,
        None => {
            let graph: Released0810InlineHistoryLens<'_> = serde_json::from_str(raw).ok()?;
            if graph.released_commit_rows.is_empty() || graph.released_revision_rows.is_empty() {
                return None;
            }
            Some(InlineDocumentMeasurement {
                live_bytes: 0,
                graph_anchor_bytes: 0,
                graph_edge_bytes: 0,
                graph_edges: 0,
                graph_bytes: raw.len() as u64,
                released_revision_bodies: graph.released_revision_rows.len() as u64,
                released_commits: graph.released_commit_rows.len() as u64,
                graph_kind: Some(InlineGraphKind::Released0810),
            })
        }
    }
}

/// `None` when the document cannot be measured (the caller then reports it
/// unknown instead of assuming a healthy split).
fn measure_inline_document(document: &[u8]) -> Option<InlineDocumentMeasurement> {
    let lens: InlineDocumentLens<'_> = serde_json::from_slice(document).ok()?;
    let mut measured = match lens.metadata.get(SESSION_TRANSCRIPT_HISTORY_STATE_KEY) {
        Some(value) => measure_inline_history(value)?,
        None => InlineDocumentMeasurement {
            live_bytes: 0,
            graph_anchor_bytes: 0,
            graph_edge_bytes: 0,
            graph_edges: 0,
            graph_bytes: 0,
            released_revision_bodies: 0,
            released_commits: 0,
            graph_kind: None,
        },
    };
    measured.live_bytes = lens.messages.get().len() as u64;
    Some(measured)
}

/// Per-session footprint findings, worst reclaimable first, plus one
/// database-wide summary whenever at least one session qualifies.
fn report_oversized_sessions(
    sessions: &BTreeMap<String, SessionFootprint>,
    gaps: &CensusGaps,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    let mut oversized: Vec<(&String, &SessionFootprint)> = sessions
        .iter()
        .filter(|(_, footprint)| footprint.is_oversized())
        .collect();
    if oversized.is_empty() {
        return;
    }
    // The cap has to spend its lines on the biggest wins: a realm where
    // thousands of sessions qualify still needs a usable report. Ties break
    // by session id so the report is stable across runs.
    oversized.sort_by_key(|(id, footprint)| (Reverse(footprint.reclaimable_bytes()), *id));

    for (session_id, footprint) in oversized.iter().take(TRANSCRIPT_HISTORY_REPORT_CAP) {
        let retained = if footprint.head_canonical() {
            format!(
                "{} retained revision strand(s) and {} rewrite commit(s) in \
                 session_strand_messages + session_rewrites",
                footprint.retained_revisions(),
                footprint.rewrite_commits()
            )
        } else {
            footprint.inline_graph_description()
        };
        diagnosis.findings.push(
            StorageFinding::new(
                FindingSeverity::Warning,
                FINDING_TRANSCRIPT_HISTORY_OVERSIZED,
                format!(
                    "session {session_id} stores {} of durable transcript for {} of live \
                     transcript, ratio {}: {retained}; {} lies outside the serialized live \
                     transcript (history plus required envelope/authority bytes)",
                    format_bytes(footprint.document_bytes()),
                    format_bytes(footprint.live_bytes()),
                    format_ratio(footprint.document_bytes(), footprint.live_bytes()),
                    format_bytes(footprint.reclaimable_bytes()),
                ),
            )
            .with_path(db_path.to_path_buf())
            .with_realm(realm),
        );
    }

    // Head-less strand sessions are excluded exactly like unmeasured ones:
    // folding their bytes in with zero live would publish a database-wide
    // ratio built on a guess (the exclusion note carries them instead).
    let measured = sessions
        .values()
        .filter(|f| !f.unmeasured && !f.split_unclassifiable());
    let (measured_sessions, document_bytes, live_bytes) =
        measured.fold((0u64, 0u64, 0u64), |(count, documents, live), footprint| {
            (
                count + 1,
                documents.saturating_add(footprint.document_bytes()),
                live.saturating_add(footprint.live_bytes()),
            )
        });
    let overflow = oversized
        .len()
        .saturating_sub(TRANSCRIPT_HISTORY_REPORT_CAP);
    let overflow_note = if overflow > 0 {
        format!("; {overflow} further session(s) over the threshold are not listed individually")
    } else {
        String::new()
    };
    diagnosis.findings.push(
        StorageFinding::new(
            FindingSeverity::Warning,
            FINDING_TRANSCRIPT_HISTORY_OVERSIZED,
            format!(
                "{} of {measured_sessions} measured session(s) exceed the \
                 {TRANSCRIPT_HISTORY_RATIO_WARN:.1}x durable-to-live threshold; database-wide {} \
                 durable for {} of live transcript, ratio {}, {} beyond the serialized live \
                 transcript{overflow_note}{}",
                oversized.len(),
                format_bytes(document_bytes),
                format_bytes(live_bytes),
                format_ratio(document_bytes, live_bytes),
                format_bytes(document_bytes.saturating_sub(live_bytes)),
                gaps.exclusion_note(),
            ),
        )
        .with_path(db_path.to_path_buf())
        .with_realm(realm),
    );
}

/// Aggregate raw inline graph shape. This is emitted even for healthy compact
/// graphs: otherwise doctor would remain silent precisely when delta
/// retention is working and operators could not distinguish it from an
/// unmeasured pool.
fn report_inline_graph_pool(
    sessions: &BTreeMap<String, SessionFootprint>,
    gaps: &CensusGaps,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    let mut compact_sessions = 0u64;
    let mut compact_anchor_bytes = 0u64;
    let mut compact_edges = 0u64;
    let mut compact_edge_bytes = 0u64;
    let mut compact_graph_bytes = 0u64;
    let mut released_sessions = 0u64;
    let mut released_bodies = 0u64;
    let mut released_commits = 0u64;
    let mut released_graph_bytes = 0u64;

    for footprint in sessions.values() {
        match footprint.inline_graph_kind {
            Some(InlineGraphKind::Compact) => {
                compact_sessions += 1;
                compact_anchor_bytes =
                    compact_anchor_bytes.saturating_add(footprint.inline_graph_anchor_bytes);
                compact_edges = compact_edges.saturating_add(footprint.inline_graph_edges);
                compact_edge_bytes =
                    compact_edge_bytes.saturating_add(footprint.inline_graph_edge_bytes);
                compact_graph_bytes =
                    compact_graph_bytes.saturating_add(footprint.inline_graph_bytes);
            }
            Some(InlineGraphKind::Released0810) => {
                released_sessions += 1;
                released_bodies =
                    released_bodies.saturating_add(footprint.inline_released_revision_bodies);
                released_commits =
                    released_commits.saturating_add(footprint.inline_released_commits);
                released_graph_bytes =
                    released_graph_bytes.saturating_add(footprint.inline_graph_bytes);
            }
            None => {}
        }
    }
    if compact_sessions == 0 && released_sessions == 0 {
        return;
    }

    let mut clauses = Vec::new();
    if compact_sessions > 0 {
        clauses.push(format!(
            "{compact_sessions} current compact inline graph(s): one anchor each / {} total, \
             {compact_edges} occurrence edge(s) / {}, {} total graph bytes including rolling \
             witnesses; no full historical revision bodies were materialized by doctor",
            format_bytes(compact_anchor_bytes),
            format_bytes(compact_edge_bytes),
            format_bytes(compact_graph_bytes),
        ));
    }
    if released_sessions > 0 {
        clauses.push(format!(
            "{released_sessions} exact released-0.8.10 inline graph(s): \
             {released_bodies} full revision bod(ies), {released_commits} rewrite commit(s), {} \
             total graph bytes",
            format_bytes(released_graph_bytes),
        ));
    }
    let message = format!(
        "`sessions.session_json` transcript-history footprint: {}{}",
        clauses.join("; "),
        gaps.exclusion_note(),
    );
    diagnosis.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_INLINE_TRANSCRIPT_GRAPH_FOOTPRINT,
            message,
        )
        .with_path(db_path.to_path_buf())
        .with_realm(realm),
    );
    if released_sessions > 0 {
        diagnosis.findings.push(
            StorageFinding::new(
                FindingSeverity::Warning,
                FINDING_RELEASED_TRANSCRIPT_GRAPH_SEMANTIC_VERIFICATION_DEFERRED,
                format!(
                    "semantic_verification_deferred=true for {released_sessions} exact \
                     released-0.8.10 inline graph(s): bounded doctor measured the frozen physical \
                     shape and {}, but did not normalize or retain arbitrary-base historical \
                     revision bodies; exact semantic proof runs at the one-time persisted-session \
                     ingress/migration boundary",
                    format_bytes(released_graph_bytes),
                ),
            )
            .with_path(db_path.to_path_buf())
            .with_realm(realm),
        );
    }
}

/// The strand pool, reported whenever it holds a row or a supersession link
/// — a healthy pool nobody can see is how this class of defect stays
/// invisible.
fn report_strand_pool(
    pool: &StrandPoolCensus,
    gaps: &CensusGaps,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    if pool.rows == 0 && pool.links == 0 {
        return;
    }
    let reclaimable = pool.retained_bytes.saturating_add(pool.unclassified_bytes);
    let duplicated = reclaimable >= STORAGE_CENSUS_RECLAIMABLE_FLOOR_BYTES
        && (pool.live_bytes == 0
            || pool.bytes as f64 / pool.live_bytes as f64 >= STRAND_DUPLICATION_RATIO_WARN);
    let severity = if duplicated {
        FindingSeverity::Warning
    } else {
        FindingSeverity::Info
    };
    let mut message = format!(
        "`session_strand_messages` holds {} row(s) / {} across {} session(s): {} row(s) / {} are \
         live head-strand prefixes and {} row(s) / {} are retained non-live revisions, \
         pool-to-live ratio {}",
        pool.rows,
        format_bytes(pool.bytes),
        pool.sessions,
        pool.live_rows,
        format_bytes(pool.live_bytes),
        pool.retained_rows,
        format_bytes(pool.retained_bytes),
        format_ratio(pool.bytes, pool.live_bytes),
    );
    if pool.unclassified_rows > 0 {
        message.push_str(&format!(
            "; {} row(s) / {} belong to sessions with no usable `session_heads` row and could not \
             be classified live-or-retained",
            pool.unclassified_rows,
            format_bytes(pool.unclassified_bytes),
        ));
    }
    if pool.links > 0 {
        message.push_str(&format!(
            "; {} `session_strand_links` supersession row(s) keep superseded strands down to \
             their divergent span (counted, not byte-measured: the row carries no payload)",
            pool.links,
        ));
    }
    message.push_str(&gaps.exclusion_note());
    diagnosis.findings.push(
        StorageFinding::new(severity, FINDING_STRAND_DUPLICATION_RECLAIMABLE, message)
            .with_path(db_path.to_path_buf())
            .with_realm(realm),
    );
}

/// Frozen blob archives: bytes held for sessions whose canonical
/// representation is the head row.
fn report_frozen_archives(
    archives: &FrozenArchiveCensus,
    gaps: &CensusGaps,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    if archives.sessions == 0 {
        return;
    }
    let severity = if archives.bytes >= STORAGE_CENSUS_RECLAIMABLE_FLOOR_BYTES {
        FindingSeverity::Warning
    } else {
        FindingSeverity::Info
    };
    // The claim is verified, not inherited: every SqliteSessionStore read
    // (load, load_meta, load_head, load_messages, load_rewrites,
    // load_rewrite_commits, and each save/delete guard) resolves the head row
    // first and only falls back to the blob row when there is none, and
    // `list` excludes blob rows that have a head row outright.
    let mut message = format!(
        "{} frozen `sessions.session_json` row(s) hold {} for session(s) that already have a \
         `session_heads` row; every SqliteSessionStore read resolves the head row first and \
         `list` excludes blob rows that have one, so these bytes are never read again \
         (crates/meerkat-store/src/sqlite_store.rs: \"The blob row is left untouched as a frozen archive \
         and is never read again once the head row exists\")",
        archives.sessions,
        format_bytes(archives.bytes),
    );
    if archives.legacy_runtime_snapshots > 0 {
        message.push_str(&format!(
            "; this database also holds {} retired `runtime_session_snapshots` row(s), which \
             supported runtimes no longer read",
            archives.legacy_runtime_snapshots,
        ));
    }
    message.push_str(&gaps.exclusion_note());
    diagnosis.findings.push(
        StorageFinding::new(severity, FINDING_FROZEN_BLOB_ARCHIVE_RECLAIMABLE, message)
            .with_path(db_path.to_path_buf())
            .with_realm(realm),
    );
}

/// Metadata cell/state/ref visibility. JSON byte totals are exact without
/// hydrating any payload; compact current, delta, owner, and lineage records
/// are reported as row counts.
fn report_head_metadata_pool(
    pool: &HeadMetadataPoolCensus,
    gaps: &CensusGaps,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    if pool.cell_rows == 0
        && pool.current_rows == 0
        && pool.state_rows == 0
        && pool.delta_rows == 0
        && pool.physical_refs == 0
        && pool.runtime_refs == 0
        && pool.unknown_refs == 0
        && pool.lineage_rows == 0
    {
        return;
    }
    let mut message = format!(
        "`session_head_metadata_cells` holds {} immutable cell row(s) / {}; \
         `session_head_metadata_current` holds {} current physical cell reference row(s); \
         `session_head_metadata_states` holds {} immutable state row(s) / {}; \
         `session_head_metadata_state_deltas` holds {} per-state delta row(s); \
         `session_head_metadata_refs` holds {} physical-head and {} runtime-boundary exact \
         owner reference row(s); `session_head_metadata_head_lineage` holds {} head-token \
         lineage row(s) (compact rows counted, not byte-measured: they carry no JSON payload)",
        pool.cell_rows,
        format_bytes(pool.cell_bytes),
        pool.current_rows,
        pool.state_rows,
        format_bytes(pool.state_identity_bytes),
        pool.delta_rows,
        pool.physical_refs,
        pool.runtime_refs,
        pool.lineage_rows,
    );
    if pool.unknown_refs > 0 {
        message.push_str(&format!(
            "; {} reference row(s) have an owner this binary does not understand",
            pool.unknown_refs,
        ));
    }
    message.push_str(&gaps.exclusion_note());
    diagnosis.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_HEAD_METADATA_SIDECAR,
            message,
        )
        .with_path(db_path.to_path_buf())
        .with_realm(realm),
    );
}

/// The census's own honesty finding: what it could not measure.
fn report_census_gaps(
    gaps: &CensusGaps,
    db_path: &Path,
    realm: &str,
    diagnosis: &mut StorageDiagnosis,
) {
    if gaps.is_empty() {
        return;
    }
    let headless = if gaps.headless_strand_sessions == 0 {
        String::new()
    } else {
        format!(
            ", and could not classify {} session(s) holding strand rows with no \
             `session_heads` row (head save not yet landed; live-or-retained split unknowable)",
            gaps.headless_strand_sessions,
        )
    };
    let pools = if gaps.pools.is_empty() {
        String::new()
    } else {
        format!(" and could not query {} at all", gaps.pools.join(", "))
    };
    diagnosis.findings.push(
        StorageFinding::new(
            FindingSeverity::Warning,
            FINDING_STORAGE_CENSUS_UNMEASURED,
            format!(
                "storage census could not measure {} durable row(s) and {} session \
                 document(s){headless}{pools}; the footprint findings exclude them, so this \
                 database's storage footprint is UNKNOWN rather than certified healthy",
                gaps.rows, gaps.documents,
            ),
        )
        .with_path(db_path.to_path_buf())
        .with_realm(realm),
    );
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Orphan/artifact sweep: stale manifest locks, lease census, `*.mfence`
/// fence locks and their `*.mpresence` siblings, `*.pre-<version>-<timestamp>`
/// backup artifacts, and `*.corrupt-<timestamp>` index quarantines.
fn sweep_artifacts(realm_dir: &Path, realm: &str, diagnosis: &mut StorageDiagnosis) {
    // Stale `.realm_manifest.lock` (creation lock; 30s mtime staleness
    // window, mirroring the store's own staleness rule).
    let manifest_lock = realm_dir.join(".realm_manifest.lock");
    if let Ok(metadata) = std::fs::metadata(&manifest_lock)
        && let Ok(modified) = metadata.modified()
        && SystemTime::now()
            .duration_since(modified)
            .unwrap_or(Duration::ZERO)
            > MANIFEST_LOCK_STALE_AFTER
    {
        diagnosis.findings.push(
            StorageFinding::new(
                FindingSeverity::Warning,
                FINDING_STALE_MANIFEST_LOCK,
                format!(
                    "manifest creation lock is older than the {}s staleness window (holder \
                     likely died; the store treats it as stale and removes it on next contention)",
                    MANIFEST_LOCK_STALE_AFTER.as_secs()
                ),
            )
            .with_path(manifest_lock)
            .with_realm(realm),
        );
    }

    // Lease census: reads only, mirrors the store's staleness rule; a lease
    // that fails serde parse is malformed/unknown-state, not proof of
    // absence (it blocks destructive prune).
    let lease_dir = realm_dir.join("leases");
    if let Ok(entries) = std::fs::read_dir(&lease_dir) {
        let now = now_unix_secs();
        let mut active = 0usize;
        let mut stale = 0usize;
        let mut unparseable = 0usize;
        let mut surfaces: Vec<String> = Vec::new();
        // Sorted so the surfaces listed in the active-lease message are
        // stable across runs (read_dir order is not).
        let mut lease_files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        lease_files.sort();
        for path in lease_files {
            match std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<RealmLeaseRecord>(&bytes).ok())
            {
                Some(record) => {
                    if now.saturating_sub(record.heartbeat_at) <= REALM_LEASE_STALE_TTL_SECS {
                        active += 1;
                        surfaces.push(format!("{} (pid {})", record.surface, record.pid));
                    } else {
                        stale += 1;
                    }
                }
                None => unparseable += 1,
            }
        }
        if active > 0 {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_ACTIVE_LEASE,
                    format!(
                        "{active} live realm lease(s): {} — the realm is in use (note: plain \
                         `rkat run` holds no lease, so absence of leases is not proof of no \
                         writer)",
                        surfaces.join(", ")
                    ),
                )
                .with_path(lease_dir.clone())
                .with_realm(realm),
            );
        }
        if stale > 0 {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Warning,
                    FINDING_ORPHANED_LEASE,
                    format!(
                        "{stale} stale lease file(s) older than the {REALM_LEASE_STALE_TTL_SECS}s \
                         heartbeat window (holder likely died)"
                    ),
                )
                .with_path(lease_dir.clone())
                .with_realm(realm),
            );
        }
        if unparseable > 0 {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Warning,
                    FINDING_UNPARSEABLE_LEASE,
                    format!(
                        "{unparseable} unparseable lease file(s); unknown liveness blocks \
                         destructive prune until removed by an operator"
                    ),
                )
                .with_path(lease_dir)
                .with_realm(realm),
            );
        }
    }

    // Derived runtime coordination files: reported as an inventory, never as
    // corruption. One finding per directory (a realm can host many sessions).
    for (dir_name, code, description) in [
        (
            crate::realm::SESSION_HOSTING_LOCK_DIR,
            FINDING_SESSION_HOSTING_LOCKS,
            "session hosting lock file(s): derived runtime files, each OS-locked by the \
             process hosting that session while it runs; not durable state, and never \
             removed while the realm is online",
        ),
        (
            crate::realm::DELIVERY_COORDINATION_DIR,
            FINDING_DELIVERY_COORDINATION_FILES,
            "delivery coordination file(s): the cold-delivery owner lock; derived \
             runtime files, not durable state",
        ),
    ] {
        let dir = realm_dir.join(dir_name);
        if !dir.is_dir() {
            continue;
        }
        let count = std::fs::read_dir(&dir).map_or(0, |entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().is_file())
                .count()
        });
        if count > 0 {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    code,
                    format!("{count} {description}"),
                )
                .with_path(dir)
                .with_realm(realm),
            );
        }
    }

    // Filesystem artifacts next to the databases (one level: realm root plus
    // the known database subdirectories).
    let scan_dirs = [
        realm_dir.to_path_buf(),
        realm_dir.join("memory"),
        realm_dir.join("sessions_jsonl"),
    ];
    for scan_dir in &scan_dirs {
        let Ok(entries) = std::fs::read_dir(scan_dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        for file in files {
            let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.ends_with(".mfence") {
                diagnosis.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Info,
                        FINDING_MAINTENANCE_FENCE_LOCK,
                        "maintenance-fence lock file (created by normal per-operation guards; \
                         held exclusively only during offline maintenance)",
                    )
                    .with_path(file.clone())
                    .with_realm(realm),
                );
            } else if name.ends_with(".mpresence") {
                diagnosis.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Info,
                        FINDING_MAINTENANCE_FENCE_LOCK,
                        "presence lock file (held shared by connections kept open across \
                         operations; maintenance creates it next to every database it fences \
                         and holds it exclusively after the fence lock)",
                    )
                    .with_path(file.clone())
                    .with_realm(realm),
                );
            } else if name.contains(".pre-") {
                diagnosis.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Info,
                        FINDING_BACKUP_ARTIFACT,
                        "migration backup artifact (`*.pre-<version>-<timestamp>`); lifecycle \
                         owned by `rkat storage prune` (Phase 6)",
                    )
                    .with_path(file.clone())
                    .with_realm(realm),
                );
            } else if name.contains(".corrupt-") {
                diagnosis.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Warning,
                        FINDING_QUARANTINED_INDEX,
                        "quarantined corrupt index file (the store rebuilt a replacement; the \
                         quarantine is kept for inspection)",
                    )
                    .with_path(file.clone())
                    .with_realm(realm),
                );
            }
        }
    }

    // Incarnation custody locks next to the per-mob databases.
    if let Ok(entries) = std::fs::read_dir(realm_dir.join("mobs")) {
        let mut locks: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|name| {
                            name.ends_with(crate::migrate::MOB_INCARNATION_CUSTODY_LOCK_SUFFIX)
                        })
            })
            .collect();
        locks.sort();
        for lock in locks {
            diagnosis.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_MOB_INCARNATION_CUSTODY_LOCK,
                    "mob incarnation custody lock file (held for its whole life by the process \
                     running the mob; never remove it: a recreated lock would let another \
                     process take over the identity leases of a mob that still runs)",
                )
                .with_path(lock)
                .with_realm(realm),
            );
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use meerkat_core::{
        ImageData, TranscriptRewriteReason, TranscriptRewriteSelection, UserMessage,
    };

    fn write_manifest(realms_root: &Path, realm_id: &str, backend: &str) -> PathBuf {
        let dir = realms_root.join(sanitize_realm_id(realm_id));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(REALM_MANIFEST_FILE_NAME),
            serde_json::to_vec_pretty(&serde_json::json!({
                "realm_id": realm_id,
                "backend": backend,
                "origin": "explicit",
                "created_at": "0",
            }))
            .unwrap(),
        )
        .unwrap();
        dir
    }

    fn scope(roots: &[&Path]) -> DiagnoseScope {
        DiagnoseScope::new(roots.iter().map(|r| r.to_path_buf()).collect())
    }

    fn codes(diagnosis: &StorageDiagnosis) -> Vec<&str> {
        diagnosis.findings.iter().map(|f| f.code.as_str()).collect()
    }

    /// The disk diagnosis reports this process's SQLite lock profile,
    /// whatever the roots hold (an absent root here), and warns exactly when
    /// the profile is not the required one.
    #[tokio::test]
    async fn disk_diagnosis_reports_this_process_sqlite_lock_profile() {
        let temp = tempfile::tempdir().unwrap();
        let diagnosis = DiskStorageMigrator
            .diagnose(&scope(&[&temp.path().join("missing")]))
            .await
            .unwrap();
        let effective = SqliteLockProfile::effective();
        assert_eq!(
            diagnosis.sqlite_lock_profile,
            Some(SqliteLockProfileReport::new(
                effective.memory_statistics,
                effective.shared_page_cache,
                effective.page_cache_overflow_statistics,
            )),
            "this test process never calls the allocator-statistics switch"
        );
        let warnings = diagnosis
            .findings
            .iter()
            .filter(|finding| finding.code == FINDING_SQLITE_LOCK_PROFILE)
            .count();
        assert_eq!(
            warnings,
            usize::from(!effective.is_required()),
            "{diagnosis:?}"
        );
    }

    #[test]
    fn sqlite_lock_profile_outside_the_required_one_is_a_warning_naming_the_fix() {
        let mut required = StorageDiagnosis::default();
        record_sqlite_lock_profile(
            &mut required,
            SqliteLockProfile::REQUIRED,
            Some(MemoryStatisticsOutcome::AlreadyOff),
        );
        assert!(required.findings.is_empty(), "{required:?}");
        assert_eq!(
            required.sqlite_lock_profile,
            Some(
                SqliteLockProfileReport::new(false, false, false)
                    .with_memory_statistics_switch(SqliteMemoryStatisticsSwitch::AlreadyOff)
            )
        );

        let mut shared = StorageDiagnosis::default();
        let profile = SqliteLockProfile {
            shared_page_cache: true,
            page_cache_overflow_statistics: true,
            ..SqliteLockProfile::REQUIRED
        };
        record_sqlite_lock_profile(&mut shared, profile, Some(MemoryStatisticsOutcome::Applied));
        assert_eq!(
            shared.sqlite_lock_profile,
            Some(
                SqliteLockProfileReport::new(false, true, true)
                    .with_memory_statistics_switch(SqliteMemoryStatisticsSwitch::Applied)
            )
        );
        assert_eq!(shared.findings.len(), 1, "{shared:?}");
        let finding = &shared.findings[0];
        assert_eq!(finding.code, FINDING_SQLITE_LOCK_PROFILE);
        assert_eq!(finding.severity, FindingSeverity::Warning);
        assert!(
            finding.message.contains(&format!(
                "LIBSQLITE3_FLAGS=\"{}\"",
                meerkat_sqlite::REQUIRED_LIBSQLITE3_FLAGS
            )),
            "{finding:?}"
        );
        assert!(!shared.has_errors());

        let mut too_late = StorageDiagnosis::default();
        record_sqlite_lock_profile(
            &mut too_late,
            SqliteLockProfile {
                memory_statistics: true,
                ..SqliteLockProfile::REQUIRED
            },
            Some(MemoryStatisticsOutcome::TooLate),
        );
        assert_eq!(
            too_late
                .sqlite_lock_profile
                .and_then(|report| report.memory_statistics_switch),
            Some(SqliteMemoryStatisticsSwitch::TooLate)
        );
        assert_eq!(codes(&too_late), [FINDING_SQLITE_LOCK_PROFILE]);
    }

    const SESSIONS_DDL: &str = "CREATE TABLE sessions (
        session_id TEXT PRIMARY KEY,
        created_at_ms INTEGER NOT NULL,
        updated_at_ms INTEGER NOT NULL,
        message_count INTEGER NOT NULL,
        total_tokens INTEGER NOT NULL,
        metadata_json TEXT NOT NULL,
        session_json BLOB NOT NULL
    )";

    fn insert_session(conn: &Connection, session: &Session) {
        conn.execute(
            "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
             total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, ?2, 0, ?3, ?4)",
            rusqlite::params![
                session.id().to_string(),
                session.messages().len() as i64,
                serde_json::to_string(session.metadata()).unwrap(),
                serde_json::to_vec(session).unwrap(),
            ],
        )
        .unwrap();
    }

    // The head-canonical session tables, exactly as `SqliteSessionStore`
    // creates them (see `sqlite_store::CREATE_SESSION_*_SQL`).
    const SESSION_HEADS_DDL: &str = "CREATE TABLE session_heads (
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

    const SESSION_STRAND_MESSAGES_DDL: &str = "CREATE TABLE session_strand_messages (
        session_id TEXT NOT NULL,
        strand TEXT NOT NULL,
        seq INTEGER NOT NULL,
        message_json BLOB NOT NULL,
        created_at_ms INTEGER NOT NULL,
        PRIMARY KEY (session_id, strand, seq)
    )";

    const SESSION_STRAND_LINKS_DDL: &str = "CREATE TABLE session_strand_links (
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

    const SESSION_REWRITES_DDL: &str = "CREATE TABLE session_rewrites (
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

    /// A sqlite session database carrying the full head-canonical schema.
    fn head_canonical_db(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(SESSIONS_DDL).unwrap();
        conn.execute_batch(SESSION_HEADS_DDL).unwrap();
        conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
        conn.execute_batch(SESSION_STRAND_LINKS_DDL).unwrap();
        conn.execute_batch(SESSION_REWRITES_DDL).unwrap();
        conn
    }

    /// One persisted transcript message carrying `payload` bytes of text.
    fn strand_message(payload: usize) -> Vec<u8> {
        serde_json::to_vec(&Message::User(UserMessage::text("x".repeat(payload)))).unwrap()
    }

    /// Insert a head row; returns the durable head bytes the census must
    /// charge to the session (`head_json` + `metadata_json`).
    fn insert_head(conn: &Connection, id: &SessionId, strand: &str, message_count: u64) -> u64 {
        let head_json = serde_json::json!({
            "id": id.to_string(),
            "strand": strand,
            "message_count": message_count,
        })
        .to_string();
        let metadata_json = "{}";
        conn.execute(
            "INSERT INTO session_heads (session_id, version, strand, head_revision, \
             message_count, rewrite_count, total_tokens, created_at_ms, updated_at_ms, \
             metadata_json, head_json, cas_token) \
             VALUES (?1, 1, ?2, 'digest', ?3, 0, 0, 0, 0, ?4, ?5, 'cas')",
            rusqlite::params![
                id.to_string(),
                strand,
                message_count as i64,
                metadata_json,
                head_json.as_bytes(),
            ],
        )
        .unwrap();
        (head_json.len() + metadata_json.len()) as u64
    }

    fn insert_strand_row(
        conn: &Connection,
        id: &SessionId,
        strand: &str,
        seq: u64,
        message_json: &[u8],
    ) {
        conn.execute(
            "INSERT INTO session_strand_messages (session_id, strand, seq, message_json, \
             created_at_ms) VALUES (?1, ?2, ?3, ?4, 0)",
            rusqlite::params![id.to_string(), strand, seq as i64, message_json],
        )
        .unwrap();
    }

    fn finding<'a>(diagnosis: &'a StorageDiagnosis, code: &str) -> Option<&'a StorageFinding> {
        diagnosis.findings.iter().find(|f| f.code == code)
    }

    #[cfg(feature = "jsonl")]
    #[tokio::test]
    async fn jsonl_projection_divergence_is_one_aggregate_warning() {
        use crate::{JsonlStore, SessionStore};

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "jsonl-diverged", "jsonl");
        let jsonl_dir = realm_dir.join("sessions_jsonl");
        let store = JsonlStore::new(jsonl_dir.clone());

        let mut mismatched = Session::new();
        let mismatched_id = mismatched.id().clone();
        store.save(&mismatched).await.unwrap();
        let extra = Session::new();
        let extra_id = extra.id().clone();
        store.save(&extra).await.unwrap();

        let healthy = diagnose_disk_roots(&scope(&[&root])).await;
        assert!(
            finding(&healthy, FINDING_JSONL_SESSION_INDEX_DIVERGED).is_none(),
            "matching authority and projection must not warn: {healthy:?}"
        );

        mismatched.push(Message::User(UserMessage::text("new canonical state")));
        std::fs::write(
            jsonl_dir.join(format!("{}.jsonl", mismatched_id.0)),
            serde_json::to_vec(&mismatched).unwrap(),
        )
        .unwrap();
        let missing = Session::new();
        std::fs::write(
            jsonl_dir.join(format!("{}.jsonl", missing.id().0)),
            serde_json::to_vec(&missing).unwrap(),
        )
        .unwrap();
        std::fs::remove_file(jsonl_dir.join(format!("{}.jsonl", extra_id.0))).unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let findings: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|item| item.code == FINDING_JSONL_SESSION_INDEX_DIVERGED)
            .collect();
        assert_eq!(findings.len(), 1, "{diagnosis:?}");
        let projection = findings[0];
        assert_eq!(projection.severity, FindingSeverity::Warning);
        assert!(projection.message.contains("missing=1"));
        assert!(projection.message.contains("extra=1"));
        assert!(projection.message.contains("mismatched=1"));
        assert!(projection.message.contains("rebuildable=true"));
    }

    #[tokio::test]
    async fn sweep_tolerates_corrupt_manifest_and_inventories_the_rest() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        write_manifest(&root, "healthy", "sqlite");
        let corrupt_dir = root.join("corrupt");
        std::fs::create_dir_all(&corrupt_dir).unwrap();
        std::fs::write(corrupt_dir.join(REALM_MANIFEST_FILE_NAME), b"not-json").unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        assert_eq!(diagnosis.inventory.len(), 2, "{diagnosis:?}");
        assert!(codes(&diagnosis).contains(&FINDING_REALM_MANIFEST_UNREADABLE));
        let healthy = diagnosis
            .inventory
            .iter()
            .find(|e| e.realm == "healthy")
            .expect("healthy entry");
        assert_eq!(healthy.backend.as_deref(), Some("sqlite"));
        let corrupt = diagnosis
            .inventory
            .iter()
            .find(|e| e.realm == "corrupt")
            .expect("corrupt entry keyed by dir name");
        assert!(corrupt.backend.is_none());
        assert!(!diagnosis.has_errors() || diagnosis.count(FindingSeverity::Error) == 1);
    }

    #[tokio::test]
    async fn split_brain_twin_detected_across_roots() {
        let temp = tempfile::tempdir().unwrap();
        let root_a = temp.path().join("a");
        let root_b = temp.path().join("b");
        write_manifest(&root_a, "team", "sqlite");
        write_manifest(&root_b, "team", "sqlite");

        let diagnosis = diagnose_disk_roots(&scope(&[&root_a, &root_b])).await;
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_SPLIT_BRAIN_REALM)
            .expect("split-brain finding");
        assert_eq!(finding.severity, FindingSeverity::Error);
        assert!(finding.message.contains("team"));
        assert!(
            finding
                .message
                .contains(&root_a.join("team").display().to_string()),
            "{}",
            finding.message
        );
        assert!(
            finding
                .message
                .contains(&root_b.join("team").display().to_string()),
            "{}",
            finding.message
        );
        // Passing the same root twice must not fabricate a twin.
        let same = diagnose_disk_roots(&scope(&[&root_a, &root_a])).await;
        assert!(!codes(&same).contains(&FINDING_SPLIT_BRAIN_REALM));
        assert_eq!(same.inventory.len(), 1);
    }

    #[tokio::test]
    async fn realm_filter_restricts_the_sweep() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        write_manifest(&root, "alpha", "sqlite");
        write_manifest(&root, "beta", "sqlite");

        let diagnosis = diagnose_disk_roots(&scope(&[&root]).with_realm("alpha")).await;
        assert_eq!(diagnosis.inventory.len(), 1);
        assert_eq!(diagnosis.inventory[0].realm, "alpha");
    }

    #[tokio::test]
    async fn no_ledger_and_future_version_are_reported() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "aged", "sqlite");
        // Pre-ledger database: tables, no meerkat_schema.
        {
            let conn = Connection::open(realm_dir.join("sessions.sqlite3")).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
        }
        // A future ledger version in a judgeable domain (jsonl-index is
        // visible feature-independently).
        {
            let index_dir = realm_dir.join("sessions_jsonl");
            std::fs::create_dir_all(&index_dir).unwrap();
            let conn = Connection::open(index_dir.join("session_index.sqlite3")).unwrap();
            conn.execute_batch(
                "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL)",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO meerkat_schema (domain, version) VALUES ('jsonl-index', 9999)",
                [],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        assert!(
            codes(&diagnosis).contains(&FINDING_NO_SCHEMA_LEDGER),
            "{diagnosis:?}"
        );
        let no_ledger = diagnosis
            .findings
            .iter()
            .find(|finding| finding.code == FINDING_NO_SCHEMA_LEDGER)
            .expect("missing-ledger finding");
        assert_eq!(no_ledger.severity, FindingSeverity::Warning);
        assert!(
            no_ledger
                .message
                .contains("refuse unversioned owned schemas")
        );
        assert!(no_ledger.message.contains("--bridge-pre-0-8-10"));
        let future = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_SCHEMA_FROM_THE_FUTURE)
            .expect("future-version finding");
        assert_eq!(future.severity, FindingSeverity::Error);
        assert!(future.message.contains("jsonl-index"));
        assert!(future.message.contains("9999"));
        // Inventory carries the ledger rows and the row-less expected domains.
        let entry = &diagnosis.inventory[0];
        let sessions_db = entry
            .databases
            .iter()
            .find(|d| d.path.ends_with("sessions.sqlite3"))
            .expect("sessions db inventory");
        assert!(
            sessions_db
                .domains
                .iter()
                .all(|(_, version)| version.is_none())
        );
        let index_db = entry
            .databases
            .iter()
            .find(|d| d.path.ends_with("session_index.sqlite3"))
            .expect("index db inventory");
        assert!(
            index_db
                .domains
                .contains(&("jsonl-index".to_string(), Some(9999)))
        );
    }

    #[tokio::test]
    async fn dangling_blob_reference_detected_and_present_blob_is_not_flagged() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "blobs", "sqlite");
        let missing_blob = BlobId::new(format!("sha256:{}", "a".repeat(64)));
        let present_blob = BlobId::new(format!("sha256:{}", "b".repeat(64)));
        // Materialize the present blob object per the Fs naming.
        let present_path = blob_object_path(&realm_dir.join("blobs"), &present_blob).unwrap();
        std::fs::create_dir_all(present_path.parent().unwrap()).unwrap();
        std::fs::write(&present_path, b"{}").unwrap();
        {
            let conn = Connection::open(realm_dir.join("sessions.sqlite3")).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            let mut session = Session::new();
            session.push(Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: ImageData::Blob {
                        blob_id: missing_blob.clone(),
                    },
                },
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: ImageData::Blob {
                        blob_id: present_blob.clone(),
                    },
                },
            ])));
            insert_session(&conn, &session);
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let dangling: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_DANGLING_BLOB_REFERENCE)
            .collect();
        assert_eq!(dangling.len(), 1, "{diagnosis:?}");
        assert!(dangling[0].message.contains(missing_blob.as_str()));
        assert!(!dangling[0].message.contains(present_blob.as_str()));
        assert!(diagnosis.has_errors());
    }

    #[tokio::test]
    async fn carried_text_and_blob_json_columns_are_readable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "carried", "sqlite");
        {
            let conn = Connection::open(realm_dir.join("sessions.sqlite3")).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            let mut session = Session::new();
            session.push(Message::User(UserMessage::text("hello")));
            // A carried store: metadata as BLOB, session document as TEXT —
            // the swapped encodings an external host may have written; both
            // are valid JsonColumnBytes payloads.
            conn.execute(
                "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
                 total_tokens, metadata_json, session_json) \
                 VALUES (?1, 0, 0, 1, 0, CAST(?2 AS BLOB), ?3)",
                rusqlite::params![
                    session.id().to_string(),
                    serde_json::to_string(session.metadata()).unwrap(),
                    serde_json::to_string(&session).unwrap(),
                ],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        assert!(
            !codes(&diagnosis).contains(&FINDING_DATABASE_UNREADABLE),
            "{diagnosis:?}"
        );
        assert!(
            !codes(&diagnosis).contains(&FINDING_SESSION_DOCUMENT_UNDECODABLE),
            "{diagnosis:?}"
        );
    }

    #[tokio::test]
    async fn future_manifest_and_external_provider_realms_are_not_disk_swept() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        // Future manifest format over a database this binary must not judge
        // (the format may have relocated the real storage).
        let future_dir = root.join("future");
        std::fs::create_dir_all(&future_dir).unwrap();
        std::fs::write(
            future_dir.join(REALM_MANIFEST_FILE_NAME),
            serde_json::to_vec_pretty(&serde_json::json!({
                "realm_id": "future",
                "backend": "sqlite",
                "manifest_format": SUPPORTED_MANIFEST_FORMAT + 1,
                "created_at": "0",
            }))
            .unwrap(),
        )
        .unwrap();
        {
            let conn = Connection::open(future_dir.join("sessions.sqlite3")).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
        }
        // Realm pinned to an external storage provider.
        let external_dir = root.join("remote");
        std::fs::create_dir_all(&external_dir).unwrap();
        std::fs::write(
            external_dir.join(REALM_MANIFEST_FILE_NAME),
            serde_json::to_vec_pretty(&serde_json::json!({
                "realm_id": "remote",
                "backend": "external:bigquery",
                "provider": "bigquery",
                "manifest_format": 2,
                "created_at": "0",
            }))
            .unwrap(),
        )
        .unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let future = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_MANIFEST_FROM_THE_FUTURE)
            .expect("future-manifest finding");
        assert_eq!(future.severity, FindingSeverity::Error);
        assert_eq!(future.realm.as_deref(), Some("future"));
        let external = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_EXTERNAL_PROVIDER_REALM)
            .expect("external-provider finding");
        assert_eq!(external.severity, FindingSeverity::Info);
        assert_eq!(external.realm.as_deref(), Some("remote"));
        // Neither realm gets a disk-shaped sweep: no database inventory, and
        // the future realm's sessions db is never inspected.
        assert_eq!(diagnosis.inventory.len(), 2);
        for entry in &diagnosis.inventory {
            assert!(entry.databases.is_empty(), "{entry:?}");
        }
        assert!(!codes(&diagnosis).contains(&FINDING_NO_SCHEMA_LEDGER));
    }

    #[tokio::test]
    async fn wrong_typed_manifest_and_database_paths_are_findings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "shapes", "sqlite");
        // A directory squatting on a required database path must not census
        // as merely absent.
        std::fs::create_dir_all(realm_dir.join("sessions.sqlite3")).unwrap();
        // A directory squatting on another realm's manifest path.
        let squatter = root.join("squatter");
        std::fs::create_dir_all(squatter.join(REALM_MANIFEST_FILE_NAME)).unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let wrong: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_STORAGE_PATH_WRONG_TYPE)
            .collect();
        assert_eq!(wrong.len(), 2, "{diagnosis:?}");
        assert!(wrong.iter().all(|f| f.severity == FindingSeverity::Error));
        assert!(diagnosis.has_errors());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn broken_symlink_database_path_is_a_finding() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "links", "sqlite");
        std::os::unix::fs::symlink(
            realm_dir.join("nowhere.sqlite3"),
            realm_dir.join("workgraph.sqlite3"),
        )
        .unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_PATH_WRONG_TYPE)
            .expect("broken-symlink finding");
        assert!(
            finding.message.contains("broken symlink"),
            "{}",
            finding.message
        );
        assert_eq!(finding.severity, FindingSeverity::Error);
    }

    /// A WorkGraph store whose host opted in to the attention weighing
    /// ledger carries that ledger's domain row beside the WorkGraph one. It
    /// is a domain this build knows: it is inventoried at its version with
    /// no unknown-domain finding. A store without the ledger reads as it
    /// always did: the domain is not expected of the file, so it is neither
    /// a finding nor an inventory line.
    #[tokio::test]
    async fn workgraph_attention_ledger_domain_is_known_and_not_expected() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let with_ledger = write_manifest(&root, "opted-in", "sqlite");
        let without_ledger = write_manifest(&root, "opted-out", "sqlite");
        for (realm_dir, domains) in [
            (
                &with_ledger,
                "('workgraph', 1), ('workgraph-attention-weighing', 1)",
            ),
            (&without_ledger, "('workgraph', 1)"),
        ] {
            let conn = Connection::open(realm_dir.join("workgraph.sqlite3")).unwrap();
            conn.execute_batch(
                "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL)",
            )
            .unwrap();
            conn.execute(
                &format!("INSERT INTO meerkat_schema (domain, version) VALUES {domains}"),
                [],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        assert!(
            !codes(&diagnosis).contains(&FINDING_UNKNOWN_LEDGER_DOMAIN),
            "{diagnosis:?}"
        );
        assert!(
            !codes(&diagnosis).contains(&FINDING_SCHEMA_FROM_THE_FUTURE),
            "{diagnosis:?}"
        );
        let workgraph_domains = |realm_dir: &std::path::Path| {
            diagnosis
                .inventory
                .iter()
                .flat_map(|entry| entry.databases.iter())
                .find(|database| database.path == realm_dir.join("workgraph.sqlite3"))
                .expect("the workgraph database is inventoried")
                .domains
                .clone()
        };
        assert_eq!(
            workgraph_domains(&with_ledger),
            vec![
                ("workgraph".to_string(), Some(1)),
                ("workgraph-attention-weighing".to_string(), Some(1)),
            ]
        );
        assert_eq!(
            workgraph_domains(&without_ledger),
            vec![("workgraph".to_string(), Some(1))]
        );
        assert!(KNOWN_LEDGER_DOMAINS.contains(&"workgraph-attention-weighing"));
        assert!(
            REALM_DATABASE_FILES
                .iter()
                .all(|(_, expected)| !expected.contains(&"workgraph-attention-weighing")),
            "a lazily provisioned domain is expected of no file"
        );
    }

    #[tokio::test]
    async fn higher_crate_domains_are_inventoried_and_unknown_domains_flagged() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "domains", "sqlite");
        {
            let conn = Connection::open(realm_dir.join("workgraph.sqlite3")).unwrap();
            conn.execute_batch(
                "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL)",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO meerkat_schema (domain, version) \
                 VALUES ('workgraph', 9999), ('from-mars', 3), \
                        ('workgraph-orders', 1), ('workgraph-dispositions', 1), ('workgraph-register', 1), \
                        ('workgraph-register-bindings', 1), ('workgraph-register-writer', 1)",
                [],
            )
            .unwrap();
        }
        {
            let conn = Connection::open(realm_dir.join("jobs.sqlite3")).unwrap();
            conn.execute_batch(
                "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL)",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO meerkat_schema (domain, version) VALUES ('jobs', 1)",
                [],
            )
            .unwrap();
        }
        let mobs_dir = realm_dir.join("mobs");
        std::fs::create_dir_all(&mobs_dir).unwrap();
        {
            let conn = Connection::open(mobs_dir.join("alpha.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL)",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO meerkat_schema (domain, version) VALUES ('mob', 2)",
                [],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        // `workgraph` is owned above this crate: its version is inventoried
        // without judgment, however large.
        assert!(
            !codes(&diagnosis).contains(&FINDING_SCHEMA_FROM_THE_FUTURE),
            "{diagnosis:?}"
        );
        let unknown = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_UNKNOWN_LEDGER_DOMAIN)
            .expect("unknown-domain finding");
        assert_eq!(unknown.severity, FindingSeverity::Warning);
        assert!(unknown.message.contains("from-mars"), "{}", unknown.message);
        // The domains the WorkGraph store provisions lazily in its file
        // (work orders, the responsibility register) are known names: the
        // one unknown domain is the only one flagged.
        let flagged: Vec<&str> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_UNKNOWN_LEDGER_DOMAIN)
            .map(|f| f.message.as_str())
            .collect();
        assert_eq!(flagged.len(), 1, "{flagged:?}");
        let entry = &diagnosis.inventory[0];
        let workgraph_db = entry
            .databases
            .iter()
            .find(|d| d.path.ends_with("workgraph.sqlite3"))
            .expect("workgraph db inventory");
        assert!(
            workgraph_db
                .domains
                .contains(&("workgraph".to_string(), Some(9999)))
        );
        for lazily_provisioned in [
            "workgraph-orders",
            "workgraph-dispositions",
            "workgraph-register",
            "workgraph-register-bindings",
            "workgraph-register-writer",
        ] {
            assert!(
                workgraph_db
                    .domains
                    .contains(&(lazily_provisioned.to_string(), Some(1))),
                "{lazily_provisioned}"
            );
        }
        let jobs_db = entry
            .databases
            .iter()
            .find(|d| d.path.ends_with("jobs.sqlite3"))
            .expect("jobs db inventory");
        assert!(jobs_db.domains.contains(&("jobs".to_string(), Some(1))));
        let mob_db = entry
            .databases
            .iter()
            .find(|d| d.path.ends_with("mobs/alpha.db"))
            .expect("mob db inventory");
        assert!(mob_db.domains.contains(&("mob".to_string(), Some(2))));
    }

    #[tokio::test]
    async fn dangling_report_cap_dedups_and_counts_the_remainder() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "flood", "sqlite");
        let over = DANGLING_BLOB_REPORT_CAP + 2;
        {
            let conn = Connection::open(realm_dir.join("sessions.sqlite3")).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            let mut blocks = Vec::new();
            for i in 0..over {
                let blob = BlobId::new(format!("sha256:{i:064x}"));
                // Each reference twice: the report must count distinct pairs.
                for _ in 0..2 {
                    blocks.push(ContentBlock::Image {
                        media_type: "image/png".to_string(),
                        data: ImageData::Blob {
                            blob_id: blob.clone(),
                        },
                    });
                }
            }
            let mut session = Session::new();
            session.push(Message::User(UserMessage::with_blocks(blocks)));
            insert_session(&conn, &session);
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let dangling: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_DANGLING_BLOB_REFERENCE)
            .collect();
        // CAP individual findings plus exactly one remainder summary.
        assert_eq!(
            dangling.len(),
            DANGLING_BLOB_REPORT_CAP + 1,
            "{diagnosis:?}"
        );
        let summary = dangling.last().unwrap();
        assert!(
            summary.message.contains("2 additional"),
            "{}",
            summary.message
        );
        assert!(
            summary.message.contains(&format!("{over} total")),
            "{}",
            summary.message
        );
    }

    #[tokio::test]
    async fn undecodable_canonical_session_document_is_an_error() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "broken", "sqlite");
        {
            let conn = Connection::open(realm_dir.join("sessions.sqlite3")).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            let session = Session::new();
            conn.execute(
                "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
                 total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, 0, 0, '{}', ?2)",
                rusqlite::params![session.id().to_string(), b"not-json".to_vec()],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_SESSION_DOCUMENT_UNDECODABLE)
            .expect("undecodable finding");
        assert_eq!(finding.severity, FindingSeverity::Error);
        assert!(diagnosis.has_errors());
    }

    /// Hosting locks and delivery coordination files are reported as derived
    /// runtime inventory (one Info finding per directory), never as errors.
    #[tokio::test]
    async fn hosting_and_delivery_coordination_files_are_derived_inventory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "coordination", "sqlite");
        let paths = crate::realm::realm_paths_in(&root, "coordination");
        assert_eq!(paths.root, realm_dir);
        std::fs::create_dir_all(paths.session_hosting_lock_dir()).unwrap();
        for index in 0..3 {
            std::fs::write(
                paths
                    .session_hosting_lock_dir()
                    .join(format!("session-{index}.lock")),
                b"",
            )
            .unwrap();
        }
        std::fs::create_dir_all(paths.delivery_coordination_dir()).unwrap();
        std::fs::write(paths.cold_delivery_lock_path(), b"").unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let hosting = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_SESSION_HOSTING_LOCKS)
            .expect("hosting inventory finding");
        assert_eq!(hosting.severity, FindingSeverity::Info);
        assert!(hosting.message.starts_with("3 "), "{}", hosting.message);
        let delivery = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_DELIVERY_COORDINATION_FILES)
            .expect("delivery inventory finding");
        assert_eq!(delivery.severity, FindingSeverity::Info);
        assert!(delivery.message.starts_with("1 "), "{}", delivery.message);
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
    }

    #[tokio::test]
    async fn artifact_and_lease_findings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "artifacts", "sqlite");
        std::fs::write(realm_dir.join("sessions.sqlite3.mfence"), b"").unwrap();
        std::fs::write(realm_dir.join("runtime.sqlite3.mpresence"), b"").unwrap();
        std::fs::write(
            realm_dir.join("sessions.sqlite3.pre-1-1700000000"),
            b"backup",
        )
        .unwrap();
        let jsonl_dir = realm_dir.join("sessions_jsonl");
        std::fs::create_dir_all(&jsonl_dir).unwrap();
        std::fs::write(jsonl_dir.join("session_index.sqlite3.corrupt-123"), b"x").unwrap();
        // Backdated manifest lock (stale).
        let lock_path = realm_dir.join(".realm_manifest.lock");
        std::fs::write(&lock_path, b"realm-manifest-lock").unwrap();
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .open(&lock_path)
            .unwrap();
        lock.set_times(
            std::fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_hours(1)),
        )
        .unwrap();
        drop(lock);
        // Leases: one active, one stale, one unparseable.
        let lease_dir = realm_dir.join("leases");
        std::fs::create_dir_all(&lease_dir).unwrap();
        let lease = |heartbeat: u64| {
            serde_json::json!({
                "realm_id": "artifacts",
                "instance_id": "i",
                "surface": "rkat-rest",
                "pid": 42,
                "started_at": heartbeat,
                "heartbeat_at": heartbeat,
            })
        };
        std::fs::write(
            lease_dir.join("live.json"),
            serde_json::to_vec(&lease(now_unix_secs())).unwrap(),
        )
        .unwrap();
        std::fs::write(
            lease_dir.join("dead.json"),
            serde_json::to_vec(&lease(1)).unwrap(),
        )
        .unwrap();
        std::fs::write(lease_dir.join("garbage.json"), b"not-json").unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let found = codes(&diagnosis);
        for expected in [
            FINDING_MAINTENANCE_FENCE_LOCK,
            FINDING_BACKUP_ARTIFACT,
            FINDING_QUARANTINED_INDEX,
            FINDING_STALE_MANIFEST_LOCK,
            FINDING_ACTIVE_LEASE,
            FINDING_ORPHANED_LEASE,
            FINDING_UNPARSEABLE_LEASE,
        ] {
            assert!(found.contains(&expected), "missing {expected}: {found:?}");
        }
        // Both lock siblings are inventoried, the presence lock as well as
        // the fence lock.
        let lock_files: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_MAINTENANCE_FENCE_LOCK)
            .filter_map(|f| f.path.clone())
            .collect();
        assert_eq!(
            lock_files,
            vec![
                realm_dir.join("runtime.sqlite3.mpresence"),
                realm_dir.join("sessions.sqlite3.mfence"),
            ]
        );
        // Artifact findings are inventory-grade or warnings, never errors.
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
    }

    /// A mob store's incarnation custody lock is inventoried, as an info
    /// finding with its path, and is no error.
    #[tokio::test]
    async fn a_mob_incarnation_custody_lock_is_inventoried() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "custody", "sqlite");
        let mobs = realm_dir.join("mobs");
        std::fs::create_dir_all(&mobs).unwrap();
        let lock = mobs.join("alpha.db.incarnation-custody");
        std::fs::write(&lock, b"").unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let custody: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_MOB_INCARNATION_CUSTODY_LOCK)
            .collect();
        assert_eq!(custody.len(), 1, "{diagnosis:?}");
        assert_eq!(custody[0].severity, FindingSeverity::Info);
        assert_eq!(custody[0].path.as_deref(), Some(lock.as_path()));
        assert!(lock.is_file());
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
    }

    #[tokio::test]
    async fn wrong_typed_realms_root_is_an_error_finding() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        // A file squatting on the realms root must not yield a clean report.
        std::fs::write(&root, b"not a directory").unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_PATH_WRONG_TYPE)
            .expect("wrong-typed root finding");
        assert_eq!(finding.severity, FindingSeverity::Error);
        assert!(diagnosis.has_errors());
        // An absent root stays a normal state, not a finding.
        let absent = diagnose_disk_roots(&scope(&[&temp.path().join("missing")])).await;
        assert!(absent.findings.is_empty(), "{absent:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unreadable_realms_root_is_an_error_finding() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&root).is_ok() {
            // Permission bits are not enforced here (e.g. running as root);
            // nothing to assert.
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        // Restore before asserting so tempdir cleanup succeeds either way.
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        let finding = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STATE_ROOT_UNREADABLE)
            .expect("unreadable root finding");
        assert_eq!(finding.severity, FindingSeverity::Error);
        assert!(diagnosis.has_errors());
    }

    #[tokio::test]
    async fn first_start_markers_are_info_when_recent_and_warning_when_stale() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        std::fs::create_dir_all(&root).unwrap();
        write_manifest(&root, "team", "sqlite");
        // Recent marker: the payload timestamp governs.
        std::fs::write(
            root.join(".realm-first-start.team.lock"),
            serde_json::to_vec(&serde_json::json!({
                "realm_id": "team",
                "pid": 42,
                "created_at_unix": now_unix_secs(),
            }))
            .unwrap(),
        )
        .unwrap();
        // Stale marker: payload timestamp far past the horizon.
        std::fs::write(
            root.join(".realm-first-start.old-team.lock"),
            serde_json::to_vec(&serde_json::json!({
                "realm_id": "old-team",
                "pid": 42,
                "created_at_unix": 1,
            }))
            .unwrap(),
        )
        .unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let markers: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_FIRST_START_MARKER)
            .collect();
        assert_eq!(markers.len(), 2, "{diagnosis:?}");
        let recent = markers
            .iter()
            .find(|f| f.realm.as_deref() == Some("team"))
            .expect("recent marker finding");
        assert_eq!(recent.severity, FindingSeverity::Info);
        let stale = markers
            .iter()
            .find(|f| f.realm.as_deref() == Some("old-team"))
            .expect("stale marker finding");
        assert_eq!(stale.severity, FindingSeverity::Warning);
        assert!(
            stale.message.contains("age-based takeover"),
            "{}",
            stale.message
        );
        // Marker findings alone never make the report an error.
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");

        // The realm filter applies to markers like it does to realm dirs.
        let filtered = diagnose_disk_roots(&scope(&[&root]).with_realm("old-team")).await;
        let filtered_markers: Vec<_> = filtered
            .findings
            .iter()
            .filter(|f| f.code == FINDING_FIRST_START_MARKER)
            .collect();
        assert_eq!(filtered_markers.len(), 1, "{filtered:?}");
        assert_eq!(filtered_markers[0].realm.as_deref(), Some("old-team"));
    }

    #[tokio::test]
    async fn explicit_roots_are_the_only_thing_read() {
        // Hermeticity: a realm outside the scoped roots is invisible.
        let temp = tempfile::tempdir().unwrap();
        let scoped = temp.path().join("scoped");
        let unscoped = temp.path().join("unscoped");
        write_manifest(&scoped, "inside", "sqlite");
        write_manifest(&unscoped, "outside", "sqlite");

        let diagnosis = diagnose_disk_roots(&scope(&[&scoped])).await;
        assert_eq!(diagnosis.inventory.len(), 1);
        assert_eq!(diagnosis.inventory[0].realm, "inside");
    }

    #[tokio::test]
    async fn oversized_transcript_history_is_measured_per_session_and_summarized() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "bloat", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let id = Session::new().id().clone();
        let message = strand_message(64 * 1024);
        let head_bytes;
        {
            let conn = head_canonical_db(&db_path);
            head_bytes = insert_head(&conn, &id, "root", 4);
            for seq in 0..4 {
                insert_strand_row(&conn, &id, "root", seq, &message);
            }
            // Six retained revisions, each a full copy of the four-message
            // transcript: the shape per-rewrite full-transcript retention
            // produces.
            for revision in 0..6u64 {
                for seq in 0..4 {
                    insert_strand_row(&conn, &id, &format!("rewrite:{revision}"), seq, &message);
                }
            }
        }
        let before = std::fs::read(&db_path).unwrap();

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let live_bytes = 4 * message.len() as u64;
        let document_bytes = head_bytes + 28 * message.len() as u64;
        let per_session = diagnosis
            .findings
            .iter()
            .find(|f| {
                f.code == FINDING_TRANSCRIPT_HISTORY_OVERSIZED
                    && f.message.contains(&id.to_string())
            })
            .expect("per-session footprint finding");
        assert_eq!(per_session.severity, FindingSeverity::Warning);
        assert_eq!(per_session.realm.as_deref(), Some("bloat"));
        assert_eq!(per_session.path.as_deref(), Some(db_path.as_path()));
        assert!(
            per_session.message.contains(&format!(
                "{:.1}x",
                document_bytes as f64 / live_bytes as f64
            )),
            "{}",
            per_session.message
        );
        assert!(
            per_session
                .message
                .contains("6 retained revision strand(s) and 0 rewrite commit(s)"),
            "{}",
            per_session.message
        );
        assert!(
            per_session
                .message
                .contains(&format_bytes(document_bytes - live_bytes)),
            "{}",
            per_session.message
        );

        let summary = diagnosis
            .findings
            .iter()
            .find(|f| {
                f.code == FINDING_TRANSCRIPT_HISTORY_OVERSIZED
                    && f.message.contains("measured session(s) exceed")
            })
            .expect("database-wide summary finding");
        assert!(
            summary
                .message
                .contains("1 of 1 measured session(s) exceed the 4.0x"),
            "{}",
            summary.message
        );
        assert!(
            !summary.message.contains("partial census"),
            "{}",
            summary.message
        );

        // The duplicated copies are visible in the strand pool too.
        let pool = finding(&diagnosis, FINDING_STRAND_DUPLICATION_RECLAIMABLE)
            .expect("strand pool finding");
        assert_eq!(pool.severity, FindingSeverity::Warning);
        assert!(pool.message.contains("holds 28 row(s)"), "{}", pool.message);
        let live_clause = format!(
            "4 row(s) / {} are live head-strand prefixes",
            format_bytes(live_bytes)
        );
        let retained_clause = format!(
            "24 row(s) / {} are retained non-live revisions",
            format_bytes(24 * message.len() as u64)
        );
        assert!(pool.message.contains(&live_clause), "{}", pool.message);
        assert!(pool.message.contains(&retained_clause), "{}", pool.message);
        assert!(
            pool.message.contains("pool-to-live ratio 7.0x"),
            "{}",
            pool.message
        );

        // Nothing was archived and nothing was unmeasurable.
        assert!(!codes(&diagnosis).contains(&FINDING_FROZEN_BLOB_ARCHIVE_RECLAIMABLE));
        assert!(!codes(&diagnosis).contains(&FINDING_STORAGE_CENSUS_UNMEASURED));
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
        // Read-only: the census measures, it never writes.
        assert_eq!(std::fs::read(&db_path).unwrap(), before);
    }

    #[tokio::test]
    async fn healthy_strand_pool_is_reported_without_a_footprint_warning() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "healthy", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let id = Session::new().id().clone();
        let message = strand_message(1024);
        {
            let conn = head_canonical_db(&db_path);
            insert_head(&conn, &id, "root", 4);
            for seq in 0..4 {
                insert_strand_row(&conn, &id, "root", seq, &message);
            }
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        assert!(
            !codes(&diagnosis).contains(&FINDING_TRANSCRIPT_HISTORY_OVERSIZED),
            "{diagnosis:?}"
        );
        assert!(!codes(&diagnosis).contains(&FINDING_FROZEN_BLOB_ARCHIVE_RECLAIMABLE));
        assert!(!codes(&diagnosis).contains(&FINDING_STORAGE_CENSUS_UNMEASURED));
        // A healthy pool is still measured out loud: an unmeasured pool is
        // exactly how this class of defect stays invisible.
        let pool = finding(&diagnosis, FINDING_STRAND_DUPLICATION_RECLAIMABLE)
            .expect("strand pool finding even when healthy");
        assert_eq!(pool.severity, FindingSeverity::Info);
        assert!(pool.message.contains("holds 4 row(s)"), "{}", pool.message);
        assert!(
            pool.message
                .contains("0 row(s) / 0 B are retained non-live revisions"),
            "{}",
            pool.message
        );
        assert!(
            pool.message.contains("pool-to-live ratio 1.0x"),
            "{}",
            pool.message
        );
        assert!(!pool.message.contains("partial census"), "{}", pool.message);
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
    }

    #[tokio::test]
    async fn frozen_blob_archives_are_counted_only_behind_a_head_row() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "archive", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");

        let mut archived = Session::new();
        archived.push(Message::User(UserMessage::text("a".repeat(1536 * 1024))));
        let archived_bytes = serde_json::to_vec(&archived).unwrap().len() as u64;
        let mut legacy = Session::new();
        legacy.push(Message::User(UserMessage::text("b".repeat(640 * 1024))));
        let legacy_bytes = serde_json::to_vec(&legacy).unwrap().len() as u64;
        let live = strand_message(1024);
        {
            let conn = head_canonical_db(&db_path);
            // Migrated session: head row canonical, blob row frozen.
            insert_session(&conn, &archived);
            insert_head(&conn, archived.id(), "root", 1);
            insert_strand_row(&conn, archived.id(), "root", 0, &live);
            // Legacy session: blob row is still the canonical document.
            insert_session(&conn, &legacy);
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let archives = finding(&diagnosis, FINDING_FROZEN_BLOB_ARCHIVE_RECLAIMABLE)
            .expect("frozen archive finding");
        assert_eq!(archives.severity, FindingSeverity::Warning);
        assert_eq!(archives.realm.as_deref(), Some("archive"));
        assert!(
            archives.message.starts_with("1 frozen"),
            "only the head-backed row is an archive: {}",
            archives.message
        );
        assert!(
            archives.message.contains(&format_bytes(archived_bytes)),
            "{}",
            archives.message
        );
        assert!(
            !archives
                .message
                .contains(&format_bytes(archived_bytes + legacy_bytes)),
            "the legacy document must not be counted as an archive: {}",
            archives.message
        );
        assert!(
            archives
                .message
                .contains("never read again once the head row exists"),
            "{}",
            archives.message
        );

        // Archive bytes are durable bytes: they count toward the session's
        // footprint, and the legacy document (all live) does not warn.
        let oversized: Vec<&StorageFinding> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_TRANSCRIPT_HISTORY_OVERSIZED)
            .collect();
        assert!(
            oversized
                .iter()
                .any(|f| f.message.contains(&archived.id().to_string())),
            "{oversized:?}"
        );
        assert!(
            !oversized
                .iter()
                .any(|f| f.message.contains(&legacy.id().to_string())),
            "{oversized:?}"
        );
    }

    #[tokio::test]
    async fn compact_inline_transcript_history_is_measured_from_raw_anchor_and_edges() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "inline", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");

        // A document whose retained history is genuinely heavy. Under delta
        // retention a rewrite costs its EDIT, so churning a small message
        // over a large transcript no longer retains much of anything — the
        // fixture has to replace large content with different large content
        // for the retained spans themselves to be worth reclaiming. That is
        // also the shape the census exists to flag now: real content churn,
        // not a small repeated replacement that delta encoding bounds.
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("c".repeat(512 * 1024))));
        session.push(Message::User(UserMessage::text("second turn")));
        for revision in 0..8 {
            let replacement = Message::User(UserMessage::text(
                format!("edited turn {revision} ").repeat(24 * 1024),
            ));
            session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                    vec![replacement],
                    TranscriptRewriteReason::new("doctor-census-fixture"),
                    None,
                    None,
                )
                .expect("rewrite commits");
        }
        let document = serde_json::to_vec(&session).unwrap();
        let decoded: serde_json::Value = serde_json::from_slice(&document).unwrap();
        let history = &decoded["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY];
        assert_eq!(
            history["format"].as_str(),
            Some(TRANSCRIPT_HISTORY_FORMAT_CURRENT)
        );
        let expected_anchor_bytes = serde_json::to_vec(&history["anchor"]).unwrap().len() as u64;
        let expected_edges = history["edges"].as_array().unwrap();
        let expected_edge_bytes = expected_edges
            .iter()
            .map(|edge| serde_json::to_vec(edge).unwrap().len() as u64)
            .sum::<u64>();
        let expected_graph_bytes = serde_json::to_vec(history).unwrap().len() as u64;
        let live_bytes = serde_json::to_string(&decoded["messages"]).unwrap().len() as u64;
        let document_bytes = document.len() as u64;
        // Guards: a fixture that stopped reproducing inline retention must
        // fail here rather than pass vacuously.
        assert_eq!(expected_edges.len(), 8);
        assert!(
            document_bytes - live_bytes >= STORAGE_CENSUS_RECLAIMABLE_FLOOR_BYTES,
            "{document_bytes} - {live_bytes}"
        );
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute(
                "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
                 total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, ?2, 0, ?3, ?4)",
                rusqlite::params![
                    session.id().to_string(),
                    session.messages().len() as i64,
                    serde_json::to_string(&decoded["metadata"]).unwrap(),
                    document.as_slice(),
                ],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let per_session = finding(&diagnosis, FINDING_TRANSCRIPT_HISTORY_OVERSIZED)
            .expect("inline footprint finding");
        assert_eq!(per_session.severity, FindingSeverity::Warning);
        assert!(
            per_session
                .message
                .contains("compact transcript graph inline in sessions.session_json"),
            "{}",
            per_session.message
        );
        assert!(
            per_session.message.contains(&format!(
                "1 anchor / {}, {} occurrence edge(s) / {}, {} total graph bytes",
                format_bytes(expected_anchor_bytes),
                expected_edges.len(),
                format_bytes(expected_edge_bytes),
                format_bytes(expected_graph_bytes),
            )),
            "{}",
            per_session.message
        );
        assert!(
            !per_session.message.contains("revision bod"),
            "compact edges must not be reported as full revision bodies: {}",
            per_session.message
        );
        let graph_pool = finding(&diagnosis, FINDING_INLINE_TRANSCRIPT_GRAPH_FOOTPRINT)
            .expect("inline compact graph footprint finding");
        assert_eq!(graph_pool.severity, FindingSeverity::Info);
        assert!(
            graph_pool.message.contains(&format!(
                "1 current compact inline graph(s): one anchor each / {} total, {} occurrence \
                 edge(s) / {}, {} total graph bytes",
                format_bytes(expected_anchor_bytes),
                expected_edges.len(),
                format_bytes(expected_edge_bytes),
                format_bytes(expected_graph_bytes),
            )),
            "{}",
            graph_pool.message
        );
        assert!(
            graph_pool
                .message
                .contains("no full historical revision bodies were materialized by doctor"),
            "{}",
            graph_pool.message
        );
        assert!(
            per_session.message.contains(&format!(
                "{:.1}x",
                document_bytes as f64 / live_bytes as f64
            )),
            "{}",
            per_session.message
        );
        assert!(
            per_session.message.contains(&format_bytes(document_bytes)),
            "{}",
            per_session.message
        );
        // No strand rows and no head rows exist here: the report must not
        // imply those pools were censused.
        assert!(!codes(&diagnosis).contains(&FINDING_STRAND_DUPLICATION_RECLAIMABLE));
        assert!(!codes(&diagnosis).contains(&FINDING_FROZEN_BLOB_ARCHIVE_RECLAIMABLE));
        assert!(!codes(&diagnosis).contains(&FINDING_STORAGE_CENSUS_UNMEASURED));
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
    }

    #[test]
    fn released_0_8_10_inline_history_is_classified_as_full_body_storage() {
        let document = br#"{
            "messages": [{"role":"user","content":[{"type":"text","text":"live"}]}],
            "metadata": {
                "session_transcript_history_state_v1": {
                    "head": "sha256:head",
                    "commits": [{"rewrite_generation":1}],
                    "revisions": [
                        {"revision":"sha256:parent","messages":[]},
                        {"revision":"sha256:head","messages":[]}
                    ],
                    "digest_format": 2
                }
            }
        }"#;
        let measured = measure_inline_document(document).expect("released graph must measure");
        assert_eq!(measured.graph_kind, Some(InlineGraphKind::Released0810));
        assert_eq!(measured.released_commits, 1);
        assert_eq!(measured.released_revision_bodies, 2);
        assert_eq!(measured.graph_edges, 0);
        assert_eq!(measured.graph_anchor_bytes, 0);
        assert!(measured.graph_bytes > 0);

        let footprint = SessionFootprint {
            inline_graph_kind: measured.graph_kind,
            inline_graph_bytes: measured.graph_bytes,
            inline_released_commits: measured.released_commits,
            inline_released_revision_bodies: measured.released_revision_bodies,
            ..SessionFootprint::default()
        };
        let sessions = BTreeMap::from([("released".to_string(), footprint)]);
        let mut diagnosis = StorageDiagnosis::default();
        report_inline_graph_pool(
            &sessions,
            &CensusGaps::default(),
            Path::new("sessions.sqlite3"),
            "released",
            &mut diagnosis,
        );
        let deferred = finding(
            &diagnosis,
            FINDING_RELEASED_TRANSCRIPT_GRAPH_SEMANTIC_VERIFICATION_DEFERRED,
        )
        .expect("released graph must report deferred semantic verification");
        assert_eq!(deferred.severity, FindingSeverity::Warning);
        assert!(
            deferred
                .message
                .contains("semantic_verification_deferred=true"),
            "{}",
            deferred.message
        );
    }

    #[test]
    fn current_inline_graph_corruption_is_not_hidden_by_raw_blob_sweep() {
        let document = format!(
            r#"{{
                "messages": [],
                "metadata": {{
                    "session_transcript_history_state_v1": {{
                        "format": "{TRANSCRIPT_HISTORY_FORMAT_CURRENT}",
                        "anchor": {{}},
                        "edges": []
                    }}
                }}
            }}"#
        );
        assert!(
            collect_inline_session_blob_refs(document.as_bytes()).is_err(),
            "raw live-message inspection must retain core-owned current graph validation"
        );
    }

    #[tokio::test]
    async fn unmeasurable_rows_report_unknown_instead_of_healthy() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "unknown", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let head_less_id = Session::new().id().clone();
        let null_head_id = Session::new().id().clone();
        let message = strand_message(512 * 1024);
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            // Deliberately permissive DDL: the real schema's NOT NULL is
            // exactly what doctor may not assume about a corrupted or
            // foreign-written file, and a NULL durable column is the row it
            // must never silently count as zero bytes.
            conn.execute_batch(
                "CREATE TABLE session_heads (
                    session_id TEXT PRIMARY KEY, version INTEGER, strand TEXT,
                    head_revision TEXT, message_count INTEGER, rewrite_count INTEGER,
                    total_tokens INTEGER, created_at_ms INTEGER, updated_at_ms INTEGER,
                    metadata_json TEXT, head_json BLOB, cas_token TEXT)",
            )
            .unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            conn.execute(
                "INSERT INTO session_heads (session_id, version, strand, head_revision, \
                 message_count, rewrite_count, total_tokens, created_at_ms, updated_at_ms, \
                 metadata_json, head_json, cas_token) \
                 VALUES (?1, 1, 'root', 'digest', 1, 0, 0, 0, 0, '{}', NULL, 'cas')",
                rusqlite::params![null_head_id.to_string()],
            )
            .unwrap();
            insert_strand_row(&conn, &null_head_id, "root", 0, &message);
            for revision in 0..3u64 {
                let strand = format!("rewrite:{revision}");
                insert_strand_row(&conn, &null_head_id, &strand, 0, &message);
            }
            // A blob document that is not JSON at all.
            conn.execute(
                "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
                 total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, 1, 0, '{}', ?2)",
                rusqlite::params![head_less_id.to_string(), b"not-json".as_slice()],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let unmeasured = finding(&diagnosis, FINDING_STORAGE_CENSUS_UNMEASURED)
            .expect("unmeasured census finding");
        assert_eq!(unmeasured.severity, FindingSeverity::Warning);
        assert_eq!(unmeasured.realm.as_deref(), Some("unknown"));
        assert!(
            unmeasured
                .message
                .contains("could not measure 1 durable row(s) and 1 session document(s)"),
            "{}",
            unmeasured.message
        );
        assert!(
            unmeasured.message.contains("UNKNOWN"),
            "{}",
            unmeasured.message
        );
        // 1.5 MiB of retained strand rows sit behind that head row, and the
        // census still refuses to publish a ratio it cannot total.
        assert!(
            !codes(&diagnosis).contains(&FINDING_TRANSCRIPT_HISTORY_OVERSIZED),
            "{diagnosis:?}"
        );
        // Every aggregate says out loud that it is partial.
        let pool = finding(&diagnosis, FINDING_STRAND_DUPLICATION_RECLAIMABLE)
            .expect("strand pool finding");
        assert!(pool.message.contains("partial census"), "{}", pool.message);
        // The undecodable document is still reported by the blob sweep.
        assert!(codes(&diagnosis).contains(&FINDING_SESSION_DOCUMENT_UNDECODABLE));
    }

    /// Before a rollback an operator needs the sessions a release without
    /// operator instructions refuses: the doctor lists the heads (and the
    /// head-less documents) written at the operator-instruction envelope,
    /// and nothing else.
    #[tokio::test]
    async fn sessions_at_the_operator_instruction_envelope_are_listed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "envelopes", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let plain_id = Session::new().id().clone();
        let instructed_id = Session::new().id().clone();
        let headless_id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(
                "CREATE TABLE session_heads (
                    session_id TEXT PRIMARY KEY, version INTEGER, strand TEXT,
                    head_revision TEXT, message_count INTEGER, rewrite_count INTEGER,
                    total_tokens INTEGER, created_at_ms INTEGER, updated_at_ms INTEGER,
                    metadata_json TEXT, head_json BLOB, cas_token TEXT)",
            )
            .unwrap();
            for (id, version) in [(&plain_id, 4), (&instructed_id, 5)] {
                conn.execute(
                    "INSERT INTO session_heads (session_id, version, strand, head_revision, \
                     message_count, rewrite_count, total_tokens, created_at_ms, updated_at_ms, \
                     metadata_json, head_json, cas_token) \
                     VALUES (?1, ?2, 'root', 'digest', 0, 0, 0, 0, 0, '{}', '{}', 'cas')",
                    rusqlite::params![id.to_string(), version],
                )
                .unwrap();
            }
            // A head-less WholeBlob document at envelope 5.
            conn.execute(
                "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
                 total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, 0, 0, '{}', ?2)",
                rusqlite::params![
                    headless_id.to_string(),
                    br#"{"version":5,"messages":[]}"#.as_slice()
                ],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = finding(&diagnosis, FINDING_OPERATOR_INSTRUCTION_ENVELOPE)
            .expect("operator-instruction envelope finding");
        assert_eq!(listed.severity, FindingSeverity::Info);
        assert_eq!(listed.realm.as_deref(), Some("envelopes"));
        assert!(
            listed.message.contains("2 session(s)"),
            "{}",
            listed.message
        );
        assert!(listed.message.contains(&instructed_id.to_string()));
        assert!(listed.message.contains(&headless_id.to_string()));
        assert!(
            !listed.message.contains(&plain_id.to_string()),
            "a session at the baseline envelope is not listed: {}",
            listed.message
        );
    }

    /// The envelope finding names every fact that writes a session at the
    /// envelope (operator-instruction entries, a rewrite record that moved an
    /// instruction activation row, a retired instruction activation body)
    /// and how an older release refuses such a session per store kind: typed
    /// at its envelope where it reads a head row first, and as malformed
    /// instruction activation history where it decodes a whole document that
    /// holds a retired body.
    #[tokio::test]
    async fn the_envelope_finding_names_its_causes_and_the_refusal_per_store_kind() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "envelope-causes", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let headless_id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute(
                "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
                 total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, 0, 0, '{}', ?2)",
                rusqlite::params![
                    headless_id.to_string(),
                    br#"{"version":5,"messages":[]}"#.as_slice()
                ],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = finding(&diagnosis, FINDING_OPERATOR_INSTRUCTION_ENVELOPE)
            .expect("operator-instruction envelope finding");
        assert!(listed.message.contains(&headless_id.to_string()));
        for named in [
            "operator-instruction entries",
            "moved an instruction activation row",
            "retired instruction activation body",
            "typed at its envelope",
            "malformed instruction activation history",
        ] {
            assert!(
                listed.message.contains(named),
                "the finding names {named:?}: {}",
                listed.message
            );
        }
        assert!(
            !listed.message.contains("carry operator instructions"),
            "a session at the envelope need not carry operator instructions: {}",
            listed.message
        );
    }

    /// A stored operator-instruction entry row written in session `origin`.
    fn instruction_entry_row(origin: &SessionId) -> serde_json::Value {
        serde_json::json!({
            "role": "system",
            "content": "[meerkat-operator-instructions-v1]",
            "instruction_entry": {
                "render_version": 1,
                "origin_session_id": origin.to_string(),
                "entry_sequence": 1,
                "kind": "delta",
                "target_generation": 1,
            },
        })
    }

    fn prompt_row() -> serde_json::Value {
        serde_json::json!({"role": "system", "content": "You are a careful assistant."})
    }

    fn question_row() -> serde_json::Value {
        serde_json::json!({"role": "user", "content": "hello"})
    }

    /// The metadata a document or a head row records for a session of `model`.
    fn metadata_naming(provider: &str, model: &str) -> serde_json::Value {
        serde_json::json!({"session_metadata": {"provider": provider, "model": model}})
    }

    /// Before a rollback an operator needs the sessions an earlier release
    /// may refuse to resume: the doctor counts the sessions whose stored
    /// transcript holds the session's OWN operator-instruction entry row
    /// after a conversation row, a head-canonical session by the live rows
    /// of its head strand and a head-less document by its messages. It names
    /// each with the model its stored metadata names, and says that
    /// the store cannot tell which of them such a release refuses. Not
    /// counted: an entry that stands ahead of the conversation, an entry
    /// another session wrote (a fork's copy), and a late entry on a strand
    /// row past the head's live rows.
    #[tokio::test]
    async fn sessions_with_their_own_instruction_entry_after_a_conversation_row_are_counted() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "late-entries", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let late_id = Session::new().id().clone();
        let unnamed_late_id = Session::new().id().clone();
        let leading_id = Session::new().id().clone();
        let copied_id = Session::new().id().clone();
        let retained_id = Session::new().id().clone();
        let headless_id = Session::new().id().clone();
        let other_id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(SESSION_HEADS_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            let head = |id: &SessionId, live_rows: usize, metadata: serde_json::Value| {
                conn.execute(
                    "INSERT INTO session_heads (session_id, version, strand, head_revision, \
                     message_count, rewrite_count, total_tokens, created_at_ms, updated_at_ms, \
                     metadata_json, head_json, cas_token) \
                     VALUES (?1, 5, 'root', 'digest', ?2, 0, 0, 0, 0, ?3, '{}', 'cas')",
                    rusqlite::params![id.to_string(), live_rows as i64, metadata.to_string()],
                )
                .unwrap();
            };
            let strand = |id: &SessionId, rows: Vec<serde_json::Value>| {
                for (seq, row) in rows.into_iter().enumerate() {
                    conn.execute(
                        "INSERT INTO session_strand_messages (session_id, strand, seq, \
                         message_json, created_at_ms) VALUES (?1, 'root', ?2, ?3, 0)",
                        rusqlite::params![id.to_string(), seq as i64, row.to_string().into_bytes()],
                    )
                    .unwrap();
                }
            };
            // Its own entry after a conversation row; the head names a model.
            head(&late_id, 3, metadata_naming("gemini", "gemini-3.5-flash"));
            strand(
                &late_id,
                vec![
                    prompt_row(),
                    question_row(),
                    instruction_entry_row(&late_id),
                ],
            );
            // The same, and the head records no model.
            head(&unnamed_late_id, 3, serde_json::json!({}));
            strand(
                &unnamed_late_id,
                vec![
                    prompt_row(),
                    question_row(),
                    instruction_entry_row(&unnamed_late_id),
                ],
            );
            // Its own entry ahead of the conversation.
            head(
                &leading_id,
                3,
                metadata_naming("gemini", "gemini-3.5-flash"),
            );
            strand(
                &leading_id,
                vec![
                    prompt_row(),
                    instruction_entry_row(&leading_id),
                    question_row(),
                ],
            );
            // An entry another session wrote, after a conversation row.
            head(&copied_id, 3, metadata_naming("gemini", "gemini-3.5-flash"));
            strand(
                &copied_id,
                vec![
                    prompt_row(),
                    question_row(),
                    instruction_entry_row(&other_id),
                ],
            );
            // Its own late entry on a strand row past the head's live rows.
            head(
                &retained_id,
                2,
                metadata_naming("gemini", "gemini-3.5-flash"),
            );
            strand(
                &retained_id,
                vec![
                    prompt_row(),
                    question_row(),
                    instruction_entry_row(&retained_id),
                ],
            );
            // A head-less document with its own late entry.
            let document = serde_json::json!({
                "version": 5,
                "messages": [prompt_row(), question_row(), instruction_entry_row(&headless_id)],
                "metadata": metadata_naming("anthropic", "claude-haiku-4-5"),
            });
            conn.execute(
                "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
                 total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, 3, 0, '{}', ?2)",
                rusqlite::params![headless_id.to_string(), document.to_string().into_bytes()],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = finding(
            &diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        )
        .expect("the finding for an own entry after a conversation row");
        assert_eq!(listed.severity, FindingSeverity::Info);
        assert_eq!(listed.realm.as_deref(), Some("late-entries"));
        assert_eq!(listed.path.as_deref(), Some(db_path.as_path()));
        assert!(
            listed.message.contains("3 session(s)"),
            "{}",
            listed.message
        );
        for named in [
            format!("{late_id} (model gemini/gemini-3.5-flash)"),
            format!("{unnamed_late_id} (model not recorded)"),
            format!("{headless_id} (model anthropic/claude-haiku-4-5)"),
        ] {
            assert!(
                listed.message.contains(&named),
                "the finding names {named:?}: {}",
                listed.message
            );
        }
        for (id, why) in [
            (&leading_id, "an entry ahead of the conversation"),
            (&copied_id, "an entry another session wrote"),
            (&retained_id, "a row past the head's live rows"),
        ] {
            assert!(
                !listed.message.contains(&id.to_string()),
                "{why} is not counted: {}",
                listed.message
            );
        }
        for said in [
            "cannot represent the operator-instruction entries already applied in session",
            "supports_mid_conversation_system_messages",
            "cannot tell",
        ] {
            assert!(
                listed.message.contains(said),
                "the finding says {said:?}: {}",
                listed.message
            );
        }
    }

    /// A current head keeps its row's own metadata map empty and commits to
    /// a metadata map that stands out of line: the head names the map's
    /// identity, `session_head_metadata_current` names, per key, the value
    /// the physical head holds, and `session_head_metadata_cells` holds the
    /// values. Every session a runtime-backed surface writes has this form,
    /// so the finding reads the model there, and only from cells that are
    /// the map the head commits to: each cell must be the value its digest
    /// and its key's route name, and together they must give the identity
    /// the head names. The heads and cells here are the core's own, written
    /// into tables built by hand. The head whose cells name a model is
    /// listed with it; a head whose map holds no session metadata records no
    /// model; and a head is listed as unreadable when the cell of the model's
    /// key is missing, when its bytes are not the value its digest names,
    /// when its current row carries another route, or when its current row
    /// names another well-formed value than the one the head commits to. The
    /// finding does not guess, and the count and the sessions stay whole.
    #[tokio::test]
    async fn a_current_heads_model_is_read_from_the_metadata_the_head_commits_to() {
        use meerkat_core::session_store::{PreparedHeadCanonicalMutation, SessionHead};

        const METADATA_CELLS_DDL: &str = "CREATE TABLE session_head_metadata_cells (
            session_id TEXT NOT NULL,
            metadata_key TEXT NOT NULL,
            key_route BLOB NOT NULL CHECK (length(key_route) = 32),
            exact_value_digest TEXT NOT NULL,
            metadata_json BLOB NOT NULL,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY (session_id, metadata_key, exact_value_digest)
        )";
        const METADATA_CURRENT_DDL: &str = "CREATE TABLE session_head_metadata_current (
            session_id TEXT NOT NULL,
            metadata_key TEXT NOT NULL,
            key_route BLOB NOT NULL CHECK (length(key_route) = 32),
            exact_value_digest TEXT NOT NULL,
            PRIMARY KEY (session_id, metadata_key)
        )";
        const KEY: &str = meerkat_core::session::SESSION_METADATA_KEY;

        // A root head of the core's own making, for a session on `model`
        // (none: a session whose metadata names no model), with its cells:
        // key, route, digest and canonical bytes of each.
        type Cell = (String, Vec<u8>, String, Vec<u8>);
        let head_of = |model: Option<&str>| -> (SessionHead, Vec<Cell>) {
            let mut session = Session::new();
            if let Some(model) = model {
                session
                    .set_session_metadata(meerkat_core::SessionMetadata {
                        model_fallback: None,
                        schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                        model: model.to_string(),
                        max_tokens: 8_192,
                        structured_output_retries: 2,
                        provider: meerkat_core::Provider::Anthropic,
                        self_hosted_server_id: None,
                        provider_params: None,
                        tooling: meerkat_core::SessionTooling::default(),
                        keep_alive: false,
                        comms_name: None,
                        peer_meta: None,
                        realm_id: None,
                        instance_id: None,
                        backend: None,
                        config_generation: None,
                        auth_binding: None,
                        mob_member_binding: None,
                    })
                    .unwrap();
            }
            let root = PreparedHeadCanonicalMutation::prepare_root(&session).unwrap();
            let cells = root
                .metadata_projection()
                .mutations()
                .iter()
                .filter_map(|mutation| mutation.successor())
                .map(|cell| {
                    (
                        cell.key().to_string(),
                        cell.key_route().to_vec(),
                        cell.identity().exact_value_digest().as_str().to_string(),
                        cell.canonical_json().to_vec(),
                    )
                })
                .collect();
            (root.successor_head().clone(), cells)
        };

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "current-heads", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let (named, named_cells) = head_of(Some("claude-haiku-4-5"));
        let (unnamed, unnamed_cells) = head_of(None);
        let (missing, missing_cells) = head_of(Some("claude-haiku-4-5"));
        let (altered, altered_cells) = head_of(Some("claude-haiku-4-5"));
        let (rerouted, rerouted_cells) = head_of(Some("claude-haiku-4-5"));
        let (swapped, swapped_cells) = head_of(Some("claude-haiku-4-5"));
        // Another model's value of the key: well formed, and no part of the
        // maps the heads above commit to.
        let (_, other_cells) = head_of(Some("claude-haiku-5-5"));
        let (_, other_route, other_digest, other_json) = other_cells
            .iter()
            .find(|(key, ..)| key == KEY)
            .cloned()
            .expect("a session's metadata is carried in a cell");
        assert!(
            named.metadata_identity.is_some() && !named.metadata.contains_key(KEY),
            "a current head commits to an out-of-line map and its own map names no model"
        );
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(SESSION_HEADS_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            conn.execute_batch(METADATA_CELLS_DDL).unwrap();
            conn.execute_batch(METADATA_CURRENT_DDL).unwrap();
            for (head, cells) in [
                (&named, &named_cells),
                (&unnamed, &unnamed_cells),
                (&missing, &missing_cells),
                (&altered, &altered_cells),
                (&rerouted, &rerouted_cells),
                (&swapped, &swapped_cells),
            ] {
                let id = head.id.to_string();
                // The head's own map and bytes as the core made them, in a row
                // at the operator-instruction envelope (as the rows above),
                // over three live rows: the session's own entry after a
                // conversation row.
                conn.execute(
                    "INSERT INTO session_heads (session_id, version, strand, head_revision, \
                     message_count, rewrite_count, total_tokens, created_at_ms, updated_at_ms, \
                     metadata_json, head_json, cas_token) \
                     VALUES (?1, 5, 'root', 'digest', 3, 0, 0, 0, 0, ?2, ?3, 'cas')",
                    rusqlite::params![
                        id,
                        serde_json::to_string(&head.metadata).unwrap(),
                        serde_json::to_vec(head).unwrap(),
                    ],
                )
                .unwrap();
                for (seq, row) in [
                    prompt_row(),
                    question_row(),
                    instruction_entry_row(&head.id),
                ]
                .into_iter()
                .enumerate()
                {
                    conn.execute(
                        "INSERT INTO session_strand_messages (session_id, strand, seq, \
                         message_json, created_at_ms) VALUES (?1, 'root', ?2, ?3, 0)",
                        rusqlite::params![id, seq as i64, row.to_string().into_bytes()],
                    )
                    .unwrap();
                }
                for (key, route, digest, json) in cells {
                    conn.execute(
                        "INSERT INTO session_head_metadata_cells (session_id, metadata_key, \
                         key_route, exact_value_digest, metadata_json, created_at_ms) \
                         VALUES (?1, ?2, ?3, ?4, ?5, 0)",
                        rusqlite::params![id, key, route, digest, json],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO session_head_metadata_current (session_id, metadata_key, \
                         key_route, exact_value_digest) VALUES (?1, ?2, ?3, ?4)",
                        rusqlite::params![id, key, route, digest],
                    )
                    .unwrap();
                }
            }
            // The cell of the model's key is gone.
            let changed = conn
                .execute(
                    "DELETE FROM session_head_metadata_cells \
                     WHERE session_id = ?1 AND metadata_key = ?2",
                    rusqlite::params![missing.id.to_string(), KEY],
                )
                .unwrap();
            assert_eq!(changed, 1);
            // The cell's bytes are another value than its digest names.
            let changed = conn
                .execute(
                    "UPDATE session_head_metadata_cells SET metadata_json = ?3 \
                     WHERE session_id = ?1 AND metadata_key = ?2",
                    rusqlite::params![altered.id.to_string(), KEY, other_json],
                )
                .unwrap();
            assert_eq!(changed, 1);
            // The current row of the key carries another route than the key's.
            let changed = conn
                .execute(
                    "UPDATE session_head_metadata_current SET key_route = zeroblob(32) \
                     WHERE session_id = ?1 AND metadata_key = ?2",
                    rusqlite::params![rerouted.id.to_string(), KEY],
                )
                .unwrap();
            assert_eq!(changed, 1);
            // The current row of the key names another well-formed value, whose
            // cell stands beside the one the head commits to.
            conn.execute(
                "INSERT INTO session_head_metadata_cells (session_id, metadata_key, \
                 key_route, exact_value_digest, metadata_json, created_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 0)",
                rusqlite::params![
                    swapped.id.to_string(),
                    KEY,
                    other_route,
                    other_digest,
                    other_json
                ],
            )
            .unwrap();
            let changed = conn
                .execute(
                    "UPDATE session_head_metadata_current SET exact_value_digest = ?3 \
                     WHERE session_id = ?1 AND metadata_key = ?2",
                    rusqlite::params![swapped.id.to_string(), KEY, other_digest],
                )
                .unwrap();
            assert_eq!(changed, 1);
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = finding(
            &diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        )
        .expect("the finding for an own entry after a conversation row");
        assert!(
            listed.message.contains(
                "6 session(s) hold their own operator-instruction entry after a conversation \
                 row (anthropic/claude-haiku-4-5: 1, model not recorded: 1, model unreadable: 4): "
            ),
            "the count, and the count per model read from the maps the heads commit to: {}",
            listed.message
        );
        for named in [
            format!("{} (model anthropic/claude-haiku-4-5)", named.id),
            format!("{} (model not recorded)", unnamed.id),
            format!("{} (model unreadable)", missing.id),
            format!("{} (model unreadable)", altered.id),
            format!("{} (model unreadable)", rerouted.id),
            format!("{} (model unreadable)", swapped.id),
        ] {
            assert!(
                listed.message.contains(&named),
                "the finding names {named:?}: {}",
                listed.message
            );
        }
        assert!(
            !listed.message.contains("claude-haiku-5-5"),
            "a value the head does not commit to names no model: {}",
            listed.message
        );
    }

    /// A head row at the operator-instruction envelope, with `own_map` as its
    /// row's own metadata map and `head_json` as its bytes, over three live
    /// rows on the root strand: the session's own operator-instruction entry
    /// after a conversation row.
    fn late_entry_head(conn: &Connection, id: &SessionId, own_map: &str, head_json: &[u8]) {
        conn.execute(
            "INSERT INTO session_heads (session_id, version, strand, head_revision, \
             message_count, rewrite_count, total_tokens, created_at_ms, updated_at_ms, \
             metadata_json, head_json, cas_token) \
             VALUES (?1, 5, 'root', 'digest', 3, 0, 0, 0, 0, ?2, ?3, 'cas')",
            rusqlite::params![id.to_string(), own_map, head_json],
        )
        .unwrap();
        for (seq, row) in [prompt_row(), question_row(), instruction_entry_row(id)]
            .into_iter()
            .enumerate()
        {
            conn.execute(
                "INSERT INTO session_strand_messages (session_id, strand, seq, \
                 message_json, created_at_ms) VALUES (?1, 'root', ?2, ?3, 0)",
                rusqlite::params![id.to_string(), seq as i64, row.to_string().into_bytes()],
            )
            .unwrap();
        }
    }

    /// A session whose metadata names `model` on Anthropic, as a surface
    /// writes it.
    fn session_on(model: &str) -> Session {
        let mut session = Session::new();
        session
            .set_session_metadata(meerkat_core::SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                model: model.to_string(),
                max_tokens: 8_192,
                structured_output_retries: 2,
                provider: meerkat_core::Provider::Anthropic,
                self_hosted_server_id: None,
                provider_params: None,
                tooling: meerkat_core::SessionTooling::default(),
                keep_alive: false,
                comms_name: None,
                peer_meta: None,
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: None,
            })
            .unwrap();
        session
    }

    /// The finding of a store whose only counted session is `id`, listed as
    /// unreadable: the count, the count per model and the session, and no
    /// word of `model`.
    fn assert_listed_alone_as_unreadable(
        diagnosis: &StorageDiagnosis,
        id: &SessionId,
        model: &str,
    ) {
        let listed = finding(
            diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        )
        .expect("the finding for an own entry after a conversation row");
        assert!(
            listed.message.contains(
                "1 session(s) hold their own operator-instruction entry after a conversation \
                 row (model unreadable: 1): "
            ),
            "the count, and the count per model: {}",
            listed.message
        );
        assert!(
            listed.message.contains(&format!("{id} (model unreadable)")),
            "the finding lists the session as unreadable: {}",
            listed.message
        );
        assert!(
            !listed.message.contains(model),
            "the finding does not guess a model: {}",
            listed.message
        );
    }

    /// A head row whose own bytes do not parse says nothing about where its
    /// metadata stands, so the census does not read the row's own map
    /// either: the session is counted and listed as unreadable, although
    /// the row's own map names a model.
    #[tokio::test]
    async fn a_head_row_that_does_not_parse_is_listed_as_unreadable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "unparsed-head", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(SESSION_HEADS_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            late_entry_head(
                &conn,
                &id,
                &metadata_naming("gemini", "gemini-3.5-flash").to_string(),
                b"not a head",
            );
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        assert_listed_alone_as_unreadable(&diagnosis, &id, "gemini-3.5-flash");
    }

    /// A head that commits to an out-of-line metadata map, in a database
    /// that holds neither of the two metadata tables: there are no rows to
    /// read the map from, so the session is counted and listed as
    /// unreadable. The head is the core's own.
    #[tokio::test]
    async fn a_current_head_in_a_database_without_the_metadata_tables_is_listed_as_unreadable() {
        use meerkat_core::session_store::PreparedHeadCanonicalMutation;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "current-head-without-tables", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let prepared =
            PreparedHeadCanonicalMutation::prepare_root(&session_on("claude-haiku-4-5")).unwrap();
        let head = prepared.successor_head().clone();
        assert!(
            head.metadata_identity.is_some()
                && !head
                    .metadata
                    .contains_key(meerkat_core::session::SESSION_METADATA_KEY),
            "a current head commits to an out-of-line map and its own map names no model"
        );
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(SESSION_HEADS_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            late_entry_head(
                &conn,
                &head.id,
                &serde_json::to_string(&head.metadata).unwrap(),
                &serde_json::to_vec(&head).unwrap(),
            );
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        assert_listed_alone_as_unreadable(&diagnosis, &head.id, "claude-haiku-4-5");
    }

    /// A head that commits to an out-of-line metadata map whose session
    /// metadata value names no model. The rows are sound: they are the map
    /// the head commits to. The value is not one a surface writes (a
    /// session's metadata always names a model), so the census lists the
    /// session as unreadable and does not call the model "not recorded". A
    /// second session in the same tables, whose value names its model, is
    /// listed with it: the rows are read. Both heads and their cells are the
    /// core's own; the first is prepared from a session document with the
    /// model taken out of its session metadata value.
    #[tokio::test]
    async fn a_current_head_whose_session_metadata_names_no_model_is_listed_as_unreadable() {
        use meerkat_core::session_store::{PreparedHeadCanonicalMutation, SessionHead};

        const METADATA_CELLS_DDL: &str = "CREATE TABLE session_head_metadata_cells (
            session_id TEXT NOT NULL,
            metadata_key TEXT NOT NULL,
            key_route BLOB NOT NULL CHECK (length(key_route) = 32),
            exact_value_digest TEXT NOT NULL,
            metadata_json BLOB NOT NULL,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY (session_id, metadata_key, exact_value_digest)
        )";
        const METADATA_CURRENT_DDL: &str = "CREATE TABLE session_head_metadata_current (
            session_id TEXT NOT NULL,
            metadata_key TEXT NOT NULL,
            key_route BLOB NOT NULL CHECK (length(key_route) = 32),
            exact_value_digest TEXT NOT NULL,
            PRIMARY KEY (session_id, metadata_key)
        )";
        const KEY: &str = meerkat_core::session::SESSION_METADATA_KEY;

        // The core's own root head of `session`, with its cells: key, route,
        // digest and canonical bytes of each.
        type Cell = (String, Vec<u8>, String, Vec<u8>);
        let head_of = |session: &Session| -> (SessionHead, Vec<Cell>) {
            let root = PreparedHeadCanonicalMutation::prepare_root(session).unwrap();
            let cells = root
                .metadata_projection()
                .mutations()
                .iter()
                .filter_map(|mutation| mutation.successor())
                .map(|cell| {
                    (
                        cell.key().to_string(),
                        cell.key_route().to_vec(),
                        cell.identity().exact_value_digest().as_str().to_string(),
                        cell.canonical_json().to_vec(),
                    )
                })
                .collect();
            (root.successor_head().clone(), cells)
        };

        // A session document as the core writes it, with the model taken out
        // of its session metadata value, read back as a session.
        let mut document = serde_json::to_value(session_on("claude-haiku-4-5")).unwrap();
        let taken_out = document
            .get_mut("metadata")
            .and_then(|metadata| metadata.get_mut(KEY))
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|value| value.remove("model"));
        assert!(
            taken_out.is_some(),
            "a session document holds the model under its session metadata"
        );
        let modelless: Session = serde_json::from_value(document).unwrap();
        let (unnamed, unnamed_cells) = head_of(&modelless);
        let (named, named_cells) = head_of(&session_on("claude-haiku-4-5"));
        let held: serde_json::Value = unnamed_cells
            .iter()
            .find(|(key, ..)| key == KEY)
            .map(|(_, _, _, json)| serde_json::from_slice(json).unwrap())
            .expect("the session metadata value is carried in a cell");
        assert!(
            unnamed.metadata_identity.is_some()
                && held.get("provider").is_some()
                && held.get("model").is_none(),
            "the head commits to a map whose session metadata value names no model: {held}"
        );

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "current-head-without-a-model", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(SESSION_HEADS_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            conn.execute_batch(METADATA_CELLS_DDL).unwrap();
            conn.execute_batch(METADATA_CURRENT_DDL).unwrap();
            for (head, cells) in [(&unnamed, &unnamed_cells), (&named, &named_cells)] {
                let id = head.id.to_string();
                late_entry_head(
                    &conn,
                    &head.id,
                    &serde_json::to_string(&head.metadata).unwrap(),
                    &serde_json::to_vec(head).unwrap(),
                );
                for (key, route, digest, json) in cells {
                    conn.execute(
                        "INSERT INTO session_head_metadata_cells (session_id, metadata_key, \
                         key_route, exact_value_digest, metadata_json, created_at_ms) \
                         VALUES (?1, ?2, ?3, ?4, ?5, 0)",
                        rusqlite::params![id, key, route, digest, json],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO session_head_metadata_current (session_id, metadata_key, \
                         key_route, exact_value_digest) VALUES (?1, ?2, ?3, ?4)",
                        rusqlite::params![id, key, route, digest],
                    )
                    .unwrap();
                }
            }
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = finding(
            &diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        )
        .expect("the finding for an own entry after a conversation row");
        assert!(
            listed.message.contains(
                "2 session(s) hold their own operator-instruction entry after a conversation \
                 row (anthropic/claude-haiku-4-5: 1, model unreadable: 1): "
            ),
            "the count, and the count per model: {}",
            listed.message
        );
        for said in [
            format!("{} (model unreadable)", unnamed.id),
            format!("{} (model anthropic/claude-haiku-4-5)", named.id),
        ] {
            assert!(
                listed.message.contains(&said),
                "the finding names {said:?}: {}",
                listed.message
            );
        }
        assert!(
            !listed.message.contains("model not recorded"),
            "a value without a model in the map a head commits to is not \"not recorded\": {}",
            listed.message
        );
    }

    /// The finding lists at most fifty sessions, the first by id, which are
    /// the oldest. An operator who reads only the listed models could miss
    /// every model an earlier release refuses, so the finding carries the
    /// count per model over ALL the sessions it counts: here fifty-five
    /// sessions, the fifty oldest on one model and the five newest on
    /// another, none of which is listed.
    #[tokio::test]
    async fn the_late_entry_finding_counts_every_model_past_the_sessions_it_lists() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "many-late-entries", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let mut ids: Vec<SessionId> = (0..55).map(|_| Session::new().id().clone()).collect();
        ids.sort_by_key(ToString::to_string);
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            for (index, id) in ids.iter().enumerate() {
                let metadata = if index < 50 {
                    metadata_naming("openai", "gpt-5.5")
                } else {
                    metadata_naming("gemini", "gemini-3.5-flash")
                };
                let document = serde_json::json!({
                    "version": 5,
                    "messages": [prompt_row(), question_row(), instruction_entry_row(id)],
                    "metadata": metadata,
                });
                conn.execute(
                    "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, \
                     message_count, total_tokens, metadata_json, session_json) \
                     VALUES (?1, 0, 0, 3, 0, '{}', ?2)",
                    rusqlite::params![id.to_string(), document.to_string().into_bytes()],
                )
                .unwrap();
            }
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = finding(
            &diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        )
        .expect("the finding for an own entry after a conversation row");
        assert!(
            listed.message.contains("55 session(s)"),
            "{}",
            listed.message
        );
        assert!(
            listed
                .message
                .contains("(gemini/gemini-3.5-flash: 5, openai/gpt-5.5: 50)"),
            "the finding counts every model over all the sessions: {}",
            listed.message
        );
        assert!(listed.message.contains("and 5 more"), "{}", listed.message);
        assert!(listed.message.contains(&ids[0].to_string()));
        for unlisted in &ids[50..] {
            assert!(
                !listed.message.contains(&unlisted.to_string()),
                "a session past the fifty listed is counted, not listed: {}",
                listed.message
            );
        }
    }

    /// After a runtime's activation one file holds a session twice: its head,
    /// which the store serves and advances, and the WholeBlob body the
    /// activation read, which stays as the copy of that moment. Where both
    /// hold the session's own late entry the session is counted once, with
    /// the answer its head gives: a head whose model cannot be read stays
    /// "model unreadable" and a head that records none stays "model not
    /// recorded", and the model that only the body names is not printed. A
    /// session without a head is still counted by its body, with the body's
    /// model.
    #[tokio::test]
    async fn a_heads_answer_stands_beside_the_whole_document_of_its_activation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "activated", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let unreadable_id = Session::new().id().clone();
        let unrecorded_id = Session::new().id().clone();
        let headless_id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(SESSION_HEADS_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            conn.execute_batch(
                "CREATE TABLE runtime_whole_blob_authority (
                    runtime_id TEXT PRIMARY KEY, authority_version INTEGER, session_id TEXT,
                    store_revision INTEGER, blob_sha256 TEXT);
                 CREATE TABLE runtime_whole_blob_bodies (
                    blob_sha256 TEXT PRIMARY KEY, session_snapshot BLOB);",
            )
            .unwrap();
            // A committed WholeBlob body of `id` that holds the session's own
            // late entry and names `model`.
            let late_body = |id: &SessionId, provider: &str, model: &str| {
                let document = serde_json::to_vec(&serde_json::json!({
                    "version": 5, "id": id,
                    "messages": [prompt_row(), question_row(), instruction_entry_row(id)],
                    "metadata": metadata_naming(provider, model),
                }))
                .unwrap();
                let blob = whole_blob_row_digest(&document);
                conn.execute(
                    "INSERT INTO runtime_whole_blob_bodies (blob_sha256, session_snapshot) \
                     VALUES (?1, ?2)",
                    rusqlite::params![blob, document],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO runtime_whole_blob_authority (runtime_id, authority_version, \
                     session_id, store_revision, blob_sha256) VALUES (?1, 1, ?2, 1, ?3)",
                    rusqlite::params![format!("rt:session:{id}"), id.to_string(), blob],
                )
                .unwrap();
            };
            // A head row that does not parse: its model is unreadable.
            late_entry_head(&conn, &unreadable_id, "{}", b"not a head");
            late_body(&unreadable_id, "gemini", "gemini-3.5-flash");
            // A released inline head whose own map names no model.
            late_entry_head(&conn, &unrecorded_id, "{}", b"{}");
            late_body(&unrecorded_id, "gemini", "gemini-3.5-flash");
            // No head: the body is the session's only record in this file.
            late_body(&headless_id, "anthropic", "claude-haiku-4-5");
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = finding(
            &diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        )
        .expect("the finding for an own entry after a conversation row");
        assert!(
            listed.message.contains(
                "3 session(s) hold their own operator-instruction entry after a conversation \
                 row (anthropic/claude-haiku-4-5: 1, model not recorded: 1, model unreadable: 1): "
            ),
            "each session once, and the count per model by the heads' answers: {}",
            listed.message
        );
        for said in [
            format!("{unreadable_id} (model unreadable)"),
            format!("{unrecorded_id} (model not recorded)"),
            format!("{headless_id} (model anthropic/claude-haiku-4-5)"),
        ] {
            assert!(
                listed.message.contains(&said),
                "the finding names {said:?}: {}",
                listed.message
            );
        }
        assert!(
            !listed.message.contains("gemini-3.5-flash"),
            "the model only an activation's body names is not printed for a session its \
             head answers: {}",
            listed.message
        );
    }

    /// A kept WholeBlob cannot replace a standalone physical head. A
    /// session with no head or head authority still reads its whole body.
    #[tokio::test]
    async fn a_kept_document_is_counted_only_without_a_head() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "kept-documents", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let folded_id = Session::new().id().clone();
        let late_head_id = Session::new().id().clone();
        let body_only_id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(SESSION_HEADS_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            conn.execute_batch(
                "CREATE TABLE runtime_whole_blob_authority (
                    runtime_id TEXT PRIMARY KEY, authority_version INTEGER, session_id TEXT,
                    store_revision INTEGER, blob_sha256 TEXT);
                 CREATE TABLE runtime_whole_blob_bodies (
                    blob_sha256 TEXT PRIMARY KEY, session_snapshot BLOB);
                 CREATE TABLE runtime_session_authority (
                    runtime_id TEXT PRIMARY KEY, authority_version INTEGER, session_id TEXT,
                    store_revision INTEGER, boundary_head_json BLOB,
                    committed_head_token TEXT);",
            )
            .unwrap();
            // A committed WholeBlob body of `id` that holds the session's own
            // late entry and names `model`.
            let late_body = |id: &SessionId, provider: &str, model: &str| {
                let document = serde_json::to_vec(&serde_json::json!({
                    "version": 5, "id": id,
                    "messages": [prompt_row(), question_row(), instruction_entry_row(id)],
                    "metadata": metadata_naming(provider, model),
                }))
                .unwrap();
                let blob = whole_blob_row_digest(&document);
                conn.execute(
                    "INSERT INTO runtime_whole_blob_bodies (blob_sha256, session_snapshot) \
                     VALUES (?1, ?2)",
                    rusqlite::params![blob, document],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO runtime_whole_blob_authority (runtime_id, authority_version, \
                     session_id, store_revision, blob_sha256) VALUES (?1, 1, ?2, 1, ?3)",
                    rusqlite::params![format!("rt:session:{id}"), id.to_string(), blob],
                )
                .unwrap();
            };
            // Activated, then compacted: the head's one entry stands ahead of
            // the conversation; the kept document still holds the late one.
            conn.execute(
                "INSERT INTO session_heads (session_id, version, strand, head_revision, \
                 message_count, rewrite_count, total_tokens, created_at_ms, updated_at_ms, \
                 metadata_json, head_json, cas_token) \
                 VALUES (?1, 5, 'root', 'digest', 3, 0, 0, 0, 0, '{}', '{}', 'cas')",
                rusqlite::params![folded_id.to_string()],
            )
            .unwrap();
            for (seq, row) in [
                prompt_row(),
                instruction_entry_row(&folded_id),
                question_row(),
            ]
            .into_iter()
            .enumerate()
            {
                conn.execute(
                    "INSERT INTO session_strand_messages (session_id, strand, seq, \
                     message_json, created_at_ms) VALUES (?1, 'root', ?2, ?3, 0)",
                    rusqlite::params![
                        folded_id.to_string(),
                        seq as i64,
                        row.to_string().into_bytes()
                    ],
                )
                .unwrap();
            }
            late_body(&folded_id, "openai", "gpt-5.5");
            // Activated, its head holds a late entry: counted by the head.
            late_entry_head(
                &conn,
                &late_head_id,
                &metadata_naming("gemini", "gemini-3.5-flash").to_string(),
                b"{}",
            );
            // A store not yet converted: the document is the current record.
            late_body(&body_only_id, "anthropic", "claude-haiku-4-5");
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = finding(
            &diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        )
        .expect("the finding for an own entry after a conversation row");
        assert!(
            listed.message.contains(
                "2 session(s) hold their own operator-instruction entry after a conversation \
                 row (anthropic/claude-haiku-4-5: 1, gemini/gemini-3.5-flash: 1): "
            ),
            "the head with a late entry and the document that is a current record: {}",
            listed.message
        );
        for said in [
            format!("{late_head_id} (model gemini/gemini-3.5-flash)"),
            format!("{body_only_id} (model anthropic/claude-haiku-4-5)"),
        ] {
            assert!(
                listed.message.contains(&said),
                "the finding names {said:?}: {}",
                listed.message
            );
        }
        assert!(
            !listed.message.contains(&folded_id.to_string()),
            "a late kept document does not override its folded head"
        );
        assert!(
            !listed.message.contains("gpt-5.5"),
            "a model that only a kept document names is not printed: {}",
            listed.message
        );
    }

    #[cfg(feature = "sqlite")]
    fn apply_late_tone(session: &mut Session) {
        use meerkat_core::{
            InstructionKey, InstructionLowering, InstructionNamespace, InstructionRevision,
            InstructionRunStart, InstructionSlot, SessionInstructionChange,
            SessionInstructionWrite,
        };
        session
            .set_session_instruction(SessionInstructionWrite {
                slot: InstructionSlot {
                    namespace: InstructionNamespace::new("app.example").unwrap(),
                    key: InstructionKey::new("tone").unwrap(),
                },
                revision: InstructionRevision::new(1).unwrap(),
                change: SessionInstructionChange::Activate {
                    body: "Answer briefly.".into(),
                    content_sha256: None,
                },
            })
            .unwrap();
        session
            .apply_run_start_instructions(
                InstructionRunStart::FreshRun,
                InstructionLowering::LeadingPrefixOnly,
                None,
            )
            .unwrap();
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn rollback_inventory_uses_the_retained_boundary_and_its_model() {
        use crate::sqlite_store::{
            SqliteSessionStore, apply_prepared_head_canonical_mutation_in_txn,
            retain_runtime_boundary_head_metadata_in_txn,
        };
        use meerkat_core::session_store::PreparedHeadCanonicalMutation;

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sessions.sqlite3");
        let _store = SqliteSessionStore::open(&path).unwrap();
        let conn = Connection::open(path).unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        tx.execute_batch("CREATE TABLE runtime_session_authority (session_id TEXT, runtime_id TEXT, \
            authority_version INTEGER, store_revision INTEGER, boundary_head_json BLOB, committed_head_token TEXT)").unwrap();
        let mut session = session_on("claude-haiku-5-5");
        session.append_system_message("You are a careful assistant.");
        session.push(serde_json::from_value(question_row()).unwrap());
        apply_late_tone(&mut session);
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).unwrap();
        let head = root.successor_head();
        assert_eq!(
            apply_prepared_head_canonical_mutation_in_txn(&tx, &root).unwrap(),
            crate::sqlite_store::HeadCanonicalMutationApplyOutcome::Applied
        );
        retain_runtime_boundary_head_metadata_in_txn(&tx, head).unwrap();
        let id = session.id().to_string();
        tx.execute(
            "INSERT INTO runtime_session_authority VALUES (?1, ?2, 1, 1, ?3, ?4)",
            rusqlite::params![
                id,
                format!("rt:session:{id}"),
                serde_json::to_vec(head).unwrap(),
                root.successor_head_token()
            ],
        )
        .unwrap();
        root.acknowledge_session(&mut session, root.successor_head_token())
            .unwrap();
        let mut changed = session.session_metadata().unwrap();
        changed.model = "claude-sonnet-5-5".into();
        session.set_session_metadata(changed).unwrap();
        session.push(serde_json::from_value(question_row()).unwrap());
        let candidate =
            PreparedHeadCanonicalMutation::prepare(&session, Some(head.clone())).unwrap();
        assert_eq!(
            apply_prepared_head_canonical_mutation_in_txn(&tx, &candidate).unwrap(),
            crate::sqlite_store::HeadCanonicalMutationApplyOutcome::Applied
        );
        let census = operator_instruction_entry_after_conversation_sessions(&tx).unwrap();
        assert_eq!(
            census.current,
            BTreeMap::from([(
                id.clone(),
                LateEntrySessionModel::Named("anthropic/claude-haiku-5-5".into())
            )])
        );
        assert!(
            census.provisional.is_empty(),
            "unowned physical divergence is not an intent"
        );

        tx.execute(
            "UPDATE runtime_session_authority SET committed_head_token='unverified'",
            [],
        )
        .unwrap();
        assert!(
            matches!(operator_instruction_entry_after_conversation_sessions(&tx),
            Err(LateEntryCensusError::UnresolvedLiveRows { session_id, .. }) if session_id == id)
        );
    }

    // Before installation there is no candidate document. The same intent
    // after installation names a late entry absent from the committed head.
    // An interrupted second intent leaves the first candidate in place.
    #[cfg(feature = "sqlite")]
    #[test]
    fn rollback_inventory_counts_only_installed_provisional_content() {
        use crate::sqlite_store::{
            SqliteSessionStore, apply_prepared_head_canonical_mutation_in_txn,
            load_head_canonical_for_runtime_in_txn, retain_runtime_boundary_head_metadata_in_txn,
        };
        use meerkat_core::session_store::PreparedHeadCanonicalMutation;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sessions.sqlite3");
        let _store = SqliteSessionStore::open(&path).unwrap();
        let conn = Connection::open(path).unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        tx.execute_batch(
            "CREATE TABLE runtime_session_authority (session_id TEXT, runtime_id TEXT PRIMARY KEY,
                 authority_version INTEGER, store_revision INTEGER, boundary_head_json BLOB, committed_head_token TEXT);
             CREATE TABLE runtime_head_canonical_provisional_tails (runtime_id TEXT PRIMARY KEY,
                 authority_version INTEGER, session_id TEXT, base_store_revision INTEGER, base_committed_head_token TEXT,
                 physical_store_revision INTEGER, physical_head_token TEXT, run_id TEXT, candidate_sequence INTEGER,
                 candidate_message_count INTEGER, candidate_conversation_digest TEXT, catalog_json BLOB,
                 compaction_intents_json BLOB, predecessor_candidate_message_count INTEGER,
                 predecessor_candidate_conversation_digest TEXT, predecessor_catalog_json BLOB,
                 predecessor_compaction_intents_json BLOB);",
        ).unwrap();
        let mut session = session_on("claude-haiku-5-5");
        session.append_system_message("You are a careful assistant.");
        session.push(serde_json::from_value(question_row()).unwrap());
        let root = PreparedHeadCanonicalMutation::prepare_root(&session).unwrap();
        let boundary = root.successor_head();
        assert_eq!(
            apply_prepared_head_canonical_mutation_in_txn(&tx, &root).unwrap(),
            crate::sqlite_store::HeadCanonicalMutationApplyOutcome::Applied
        );
        retain_runtime_boundary_head_metadata_in_txn(&tx, boundary).unwrap();
        let id = session.id().to_string();
        let runtime_id = format!("rt:session:{id}");
        tx.execute(
            "INSERT INTO runtime_session_authority VALUES (?1, ?2, 1, 1, ?3, ?4)",
            rusqlite::params![
                id,
                runtime_id,
                serde_json::to_vec(boundary).unwrap(),
                root.successor_head_token()
            ],
        )
        .unwrap();
        root.acknowledge_session(&mut session, root.successor_head_token())
            .unwrap();
        let mut metadata = session.session_metadata().unwrap();
        metadata.model = "claude-sonnet-5-5".into();
        session.set_session_metadata(metadata).unwrap();
        apply_late_tone(&mut session);
        let first =
            PreparedHeadCanonicalMutation::prepare_intra_turn(&session, boundary, boundary.clone())
                .unwrap();
        let installed = first.successor_head();
        let run = meerkat_core::lifecycle::RunId::new();
        let catalog = |head: &meerkat_core::SessionHead| {
            serde_json::json!({
                "session_id": head.id, "persistence_profile": "head_canonical_v1",
                "created_at": head.created_at, "updated_at": head.updated_at,
                "message_count": head.message_count, "total_tokens": head.usage.total_tokens(),
                "labels": {}, "lifecycle_terminal": null, "runtime_state": null,
            })
        };
        tx.execute("INSERT INTO runtime_head_canonical_provisional_tails
            (runtime_id, authority_version, session_id, base_store_revision, base_committed_head_token,
             physical_store_revision, physical_head_token, run_id, candidate_sequence, candidate_message_count,
             candidate_conversation_digest, catalog_json, compaction_intents_json)
             VALUES (?1, 1, ?2, 1, ?3, 2, ?4, ?5, 1, ?6, ?7, ?8, '[]')",
            rusqlite::params![runtime_id, id, root.successor_head_token(), first.successor_head_token(),
                run.to_string(), installed.message_count, installed.head_revision, serde_json::to_vec(&catalog(installed)).unwrap()]).unwrap();

        let read = || operator_instruction_entry_after_conversation_sessions(&tx).unwrap();
        assert_eq!(
            read(),
            LateEntryCensus::default(),
            "an unapplied first intent has no rows"
        );
        assert_eq!(
            apply_prepared_head_canonical_mutation_in_txn(&tx, &first).unwrap(),
            crate::sqlite_store::HeadCanonicalMutationApplyOutcome::Applied
        );
        let candidate_only = LateEntryCensus {
            current: BTreeMap::new(),
            provisional: BTreeMap::from([(
                id.clone(),
                LateEntrySessionModel::Named("anthropic/claude-sonnet-5-5".to_owned()),
            )]),
        };
        assert_eq!(
            read(),
            candidate_only,
            "use the installed transcript and its own metadata"
        );
        // As in the session checkpointer, the next append extends the physical head
        // named by the prior receipt. The runtime boundary is still the original root.
        let (physical, token) = load_head_canonical_for_runtime_in_txn(&tx, session.id())
            .unwrap()
            .unwrap();
        let (committed, base, prior): (String, String, String) = tx
            .query_row(
                "SELECT a.committed_head_token, p.base_committed_head_token, p.physical_head_token
             FROM runtime_session_authority a JOIN runtime_head_canonical_provisional_tails p
             USING (runtime_id) WHERE a.runtime_id = ?1 AND p.run_id = ?2",
                rusqlite::params![runtime_id, run.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(committed, root.successor_head_token());
        assert_eq!(base, committed);
        assert_eq!(prior, token);
        assert_ne!(prior, committed);
        first
            .acknowledge_physical_projection(&mut session, &token)
            .unwrap();
        session.push(serde_json::from_value(question_row()).unwrap());
        let next = PreparedHeadCanonicalMutation::prepare_intra_turn(
            &session,
            &physical,
            physical.clone(),
        )
        .unwrap();
        let target = next.successor_head();
        tx.execute("UPDATE runtime_head_canonical_provisional_tails SET
            predecessor_candidate_message_count = candidate_message_count,
            predecessor_candidate_conversation_digest = candidate_conversation_digest,
            predecessor_catalog_json = catalog_json, predecessor_compaction_intents_json = compaction_intents_json,
            physical_store_revision = 3, physical_head_token = ?1, candidate_sequence = 2,
            candidate_message_count = ?2, candidate_conversation_digest = ?3, catalog_json = ?4 WHERE runtime_id = ?5",
            rusqlite::params![next.successor_head_token(), target.message_count, target.head_revision,
                serde_json::to_vec(&catalog(target)).unwrap(), runtime_id]).unwrap();
        assert_eq!(
            read(),
            candidate_only,
            "the former candidate remains installed"
        );
        tx.execute("UPDATE runtime_head_canonical_provisional_tails SET predecessor_candidate_conversation_digest = 'not-the-predecessor'", []).unwrap();
        assert!(
            matches!(operator_instruction_entry_after_conversation_sessions(&tx),
            Err(LateEntryCensusError::UnresolvedLiveRows { session_id, .. }) if session_id == id)
        );
        tx.execute("DELETE FROM runtime_head_canonical_provisional_tails", [])
            .unwrap();
        assert_eq!(
            read(),
            LateEntryCensus::default(),
            "the physical head alone grants no provisional authority"
        );
    }

    /// A head counts three live rows and its strand holds two: the third is
    /// a row the head names and the store does not hold, so whether the
    /// session holds its own late entry is not known. The census does not
    /// leave the session out silently and reads no other record in its
    /// place: it counts nothing for the database and names the session whose
    /// rows do not resolve, as a warning. The finding for late entries is
    /// absent, although another session of the file holds a late entry.
    #[tokio::test]
    async fn a_head_whose_live_rows_do_not_resolve_is_named_not_left_out() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "missing-row", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let short_id = Session::new().id().clone();
        let late_id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(SESSION_HEADS_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            // A head that counts three live rows over a strand that holds two.
            conn.execute(
                "INSERT INTO session_heads (session_id, version, strand, head_revision, \
                 message_count, rewrite_count, total_tokens, created_at_ms, updated_at_ms, \
                 metadata_json, head_json, cas_token) \
                 VALUES (?1, 5, 'root', 'digest', 3, 0, 0, 0, 0, '{}', '{}', 'cas')",
                rusqlite::params![short_id.to_string()],
            )
            .unwrap();
            for (seq, row) in [prompt_row(), question_row()].into_iter().enumerate() {
                conn.execute(
                    "INSERT INTO session_strand_messages (session_id, strand, seq, \
                     message_json, created_at_ms) VALUES (?1, 'root', ?2, ?3, 0)",
                    rusqlite::params![
                        short_id.to_string(),
                        seq as i64,
                        row.to_string().into_bytes()
                    ],
                )
                .unwrap();
            }
            // A sound head with its own late entry.
            late_entry_head(&conn, &late_id, "{}", b"{}");
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        assert!(
            finding(
                &diagnosis,
                FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION
            )
            .is_none(),
            "no count is given for a database with a head whose rows do not resolve: {:#?}",
            diagnosis.findings
        );
        let unmeasured = diagnosis
            .findings
            .iter()
            .find(|finding| {
                finding.code == FINDING_STORAGE_CENSUS_UNMEASURED
                    && finding.message.contains(&short_id.to_string())
            })
            .expect("the census says which session it could not read");
        assert_eq!(unmeasured.severity, FindingSeverity::Warning);
        assert!(
            unmeasured.message.contains(
                "could not count the sessions that hold their own operator-instruction entry \
                 after a conversation row"
            ) && unmeasured
                .message
                .contains("strand root holds 2 of its rows 0..3"),
            "the census names what does not resolve: {}",
            unmeasured.message
        );
    }

    /// The warning of a database whose late-entry census could not read the
    /// live rows of `id`: no count for the database, the session named, and
    /// `reason` said.
    fn assert_census_names_unresolved(diagnosis: &StorageDiagnosis, id: &SessionId, reason: &str) {
        assert!(
            finding(
                diagnosis,
                FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION
            )
            .is_none(),
            "no count is given for a database with a head whose rows do not resolve: {:#?}",
            diagnosis.findings
        );
        let unmeasured = diagnosis
            .findings
            .iter()
            .find(|finding| {
                finding.code == FINDING_STORAGE_CENSUS_UNMEASURED
                    && finding.message.contains(&id.to_string())
            })
            .expect("the census says which session it could not read");
        assert_eq!(unmeasured.severity, FindingSeverity::Warning);
        assert!(
            unmeasured.message.contains(
                "could not count the sessions that hold their own operator-instruction entry \
                 after a conversation row"
            ) && unmeasured.message.contains(reason),
            "the census names what does not resolve ({reason}): {}",
            unmeasured.message
        );
    }

    /// A head whose strand has a link the store itself refuses: its spans are
    /// out of order, or one of its numbers is negative. The store does not
    /// read such a session, so the census does not guess which rows the head
    /// serves: it counts nothing for the database and names the session,
    /// although the head's own strand holds a late entry and another session
    /// of the file holds one too.
    #[tokio::test]
    async fn a_head_whose_link_the_store_refuses_is_named_not_left_out() {
        // Spans out of order, then a negative number.
        for (strand_len, splice_start, splice_end, successor_end) in
            [(3_i64, 2_i64, 1_i64, 2_i64), (3, -1, 1, 1)]
        {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("realms");
            let realm_dir = write_manifest(&root, "refused-link", "sqlite");
            let db_path = realm_dir.join("sessions.sqlite3");
            let refused_id = Session::new().id().clone();
            let late_id = Session::new().id().clone();
            {
                let conn = Connection::open(&db_path).unwrap();
                conn.execute_batch(SESSIONS_DDL).unwrap();
                conn.execute_batch(SESSION_HEADS_DDL).unwrap();
                conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
                conn.execute_batch(SESSION_STRAND_LINKS_DDL).unwrap();
                late_entry_head(&conn, &refused_id, "{}", b"{}");
                conn.execute(
                    "INSERT INTO session_strand_links (session_id, strand, successor, strand_len, \
                     splice_start, splice_end, successor_end, created_at_ms) \
                     VALUES (?1, 'root', 'older', ?2, ?3, ?4, ?5, 0)",
                    rusqlite::params![
                        refused_id.to_string(),
                        strand_len,
                        splice_start,
                        splice_end,
                        successor_end
                    ],
                )
                .unwrap();
                late_entry_head(&conn, &late_id, "{}", b"{}");
            }

            let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

            assert_census_names_unresolved(
                &diagnosis,
                &refused_id,
                "the link of strand root is not one the store reads",
            );
        }
    }

    /// A head whose links run in a circle: its strand takes every row from a
    /// second strand, which takes every row from the first. Each link alone
    /// is well formed; together they run through more strands than the
    /// session links, which the store refuses. The census counts nothing for
    /// the database and names the session.
    #[tokio::test]
    async fn a_head_whose_links_run_in_a_circle_is_named_not_left_out() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "circular-links", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let circular_id = Session::new().id().clone();
        let late_id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            conn.execute_batch(SESSION_HEADS_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_MESSAGES_DDL).unwrap();
            conn.execute_batch(SESSION_STRAND_LINKS_DDL).unwrap();
            late_entry_head(&conn, &circular_id, "{}", b"{}");
            // Each strand holds no row of its own below its length: all three
            // are rows of the other.
            for (strand, successor) in [("root", "other"), ("other", "root")] {
                conn.execute(
                    "INSERT INTO session_strand_links (session_id, strand, successor, strand_len, \
                     splice_start, splice_end, successor_end, created_at_ms) \
                     VALUES (?1, ?2, ?3, 3, 3, 3, 3, 0)",
                    rusqlite::params![circular_id.to_string(), strand, successor],
                )
                .unwrap();
            }
            late_entry_head(&conn, &late_id, "{}", b"{}");
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        assert_census_names_unresolved(
            &diagnosis,
            &circular_id,
            "the links from strand root run through more strands than the session links",
        );
    }

    #[test]
    fn an_inline_downgrade_census_checks_the_row_count_and_any_recorded_owner() {
        let conn = Connection::open_in_memory().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        tx.execute_batch(SESSIONS_DDL).unwrap();
        let owner = SessionId::new();
        let put = |count: i64, doc: serde_json::Value| {
            tx.execute(
                "INSERT OR REPLACE INTO sessions (session_id, created_at_ms, updated_at_ms, \
                 message_count, total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, ?2, 0, '{}', ?3)",
                rusqlite::params![owner.to_string(), count, serde_json::to_vec(&doc).unwrap()],
            )
            .unwrap();
        };
        let mut valid =
            serde_json::json!({"messages": [question_row(), instruction_entry_row(&owner)]});
        put(2, valid.clone());
        let expected = LateEntryCensus {
            current: BTreeMap::from([(owner.to_string(), LateEntrySessionModel::NotRecorded)]),
            provisional: BTreeMap::new(),
        };
        assert_eq!(
            operator_instruction_entry_after_conversation_sessions(&tx).unwrap(),
            expected
        );
        valid["id"] = serde_json::json!(owner);
        put(2, valid);
        assert_eq!(
            operator_instruction_entry_after_conversation_sessions(&tx).unwrap(),
            expected
        );
        let foreign = SessionId::new();
        for (count, body) in [
            (
                2,
                serde_json::json!({"id": owner, "messages": [question_row()]}),
            ),
            (
                2,
                serde_json::json!({"id": foreign, "messages": [question_row(), instruction_entry_row(&foreign)]}),
            ),
            (0, serde_json::json!({"id": null, "messages": []})),
            (-1, serde_json::json!({"messages": []})),
        ] {
            put(count, body);
            assert!(
                matches!(operator_instruction_entry_after_conversation_sessions(&tx),
                Err(LateEntryCensusError::UnresolvedLiveRows { session_id, .. }) if session_id == owner.to_string())
            );
        }
    }

    #[test]
    fn a_committed_whole_blob_supersedes_the_inline_copy_but_a_candidate_does_not() {
        let conn = Connection::open_in_memory().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        tx.execute_batch(SESSIONS_DDL).unwrap();
        tx.execute_batch(
            "CREATE TABLE runtime_whole_blob_authority (session_id TEXT PRIMARY KEY, blob_sha256 TEXT);
             CREATE TABLE runtime_whole_blob_provisional_tails (session_id TEXT PRIMARY KEY, candidate_blob_sha256 TEXT);
             CREATE TABLE runtime_whole_blob_bodies (blob_sha256 TEXT PRIMARY KEY, session_snapshot BLOB);",
        )
        .unwrap();
        let owner = SessionId::new();
        let key = owner.to_string();
        let late = || vec![question_row(), instruction_entry_row(&owner)];
        let body = |provider: &str, model: &str, messages: Vec<serde_json::Value>| {
            serde_json::to_vec(&serde_json::json!({
                "id": owner, "messages": messages, "metadata": metadata_naming(provider, model),
            }))
            .unwrap()
        };
        let store_blob = |bytes: &[u8]| {
            let digest = whole_blob_row_digest(bytes);
            tx.execute(
                "INSERT INTO runtime_whole_blob_bodies VALUES (?1, ?2)",
                rusqlite::params![digest, bytes],
            )
            .unwrap();
            digest
        };
        tx.execute(
            "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
             total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, 2, 0, '{}', ?2)",
            rusqlite::params![key, body("openai", "gpt-5.5", late())],
        )
        .unwrap();
        let candidate = store_blob(&body("gemini", "gemini-3.5-flash", late()));
        tx.execute(
            "INSERT INTO runtime_whole_blob_provisional_tails VALUES (?1, ?2)",
            rusqlite::params![key, candidate],
        )
        .unwrap();
        let group = |model: &str| {
            BTreeMap::from([(key.clone(), LateEntrySessionModel::Named(model.to_owned()))])
        };
        let read = || operator_instruction_entry_after_conversation_sessions(&tx);
        let provisional = group("gemini/gemini-3.5-flash");
        assert_eq!(
            read().unwrap(),
            LateEntryCensus {
                current: group("openai/gpt-5.5"),
                provisional: provisional.clone(),
            }
        );

        let set_committed = |digest: &str| {
            tx.execute(
                "INSERT OR REPLACE INTO runtime_whole_blob_authority VALUES (?1, ?2)",
                rusqlite::params![key, digest],
            )
            .unwrap();
        };
        set_committed(&store_blob(&body(
            "anthropic",
            "claude-sonnet-4-6",
            vec![question_row()],
        )));
        assert_eq!(
            read().unwrap(),
            LateEntryCensus {
                current: BTreeMap::new(),
                provisional: provisional.clone(),
            }
        );
        set_committed(&store_blob(&body("anthropic", "claude-sonnet-4-6", late())));
        assert_eq!(
            read().unwrap(),
            LateEntryCensus {
                current: group("anthropic/claude-sonnet-4-6"),
                provisional,
            }
        );
        set_committed("missing");
        assert!(
            matches!(read(), Err(LateEntryCensusError::UnresolvedLiveRows { session_id, reason })
            if session_id == key && reason == "the referenced document is missing")
        );
    }

    #[test]
    fn an_unreadable_whole_blob_reference_does_not_count_as_an_empty_transcript() {
        for (table, key) in [
            ("runtime_whole_blob_authority", "blob_sha256"),
            (
                "runtime_whole_blob_provisional_tails",
                "candidate_blob_sha256",
            ),
        ] {
            let conn = Connection::open_in_memory().unwrap();
            let tx = conn.unchecked_transaction().unwrap();
            let owner = SessionId::new().to_string();
            tx.execute(
                &format!("CREATE TABLE {table} (session_id TEXT, {key} TEXT)"),
                [],
            )
            .unwrap();
            tx.execute(
                &format!("INSERT INTO {table} VALUES (?1, 'missing')"),
                [&owner],
            )
            .unwrap();
            let assert_unresolved = || {
                assert!(matches!(
                    operator_instruction_entry_after_conversation_sessions(&tx),
                    Err(LateEntryCensusError::UnresolvedLiveRows { session_id, .. }) if session_id == owner
                ));
            };
            assert_unresolved();
            tx.execute("CREATE TABLE runtime_whole_blob_bodies (blob_sha256 TEXT PRIMARY KEY, session_snapshot BLOB)", []).unwrap();
            assert_unresolved();
            let put = |body: &[u8], digest: &str| {
                tx.execute(
                    "INSERT OR REPLACE INTO runtime_whole_blob_bodies VALUES (?1, ?2)",
                    rusqlite::params![digest, body],
                )
                .unwrap();
                tx.execute(&format!("UPDATE {table} SET {key} = ?1"), [digest])
                    .unwrap();
            };
            for invalid in [
                b"not JSON".to_vec(),
                serde_json::to_vec(&serde_json::json!({"id": owner})).unwrap(),
                serde_json::to_vec(&serde_json::json!({"id": owner, "messages": [null]})).unwrap(),
                br#"{"messages":[]}"#.to_vec(),
                serde_json::to_vec(&serde_json::json!({"id": SessionId::new(), "messages": []}))
                    .unwrap(),
            ] {
                put(&invalid, &whole_blob_row_digest(&invalid));
                assert_unresolved();
            }
            let empty =
                serde_json::to_vec(&serde_json::json!({"id": owner, "messages": []})).unwrap();
            put(&empty, &whole_blob_row_digest(b"different bytes"));
            assert_unresolved();
            put(&empty, &whole_blob_row_digest(&empty));
            assert_eq!(
                operator_instruction_entry_after_conversation_sessions(&tx).unwrap(),
                LateEntryCensus::default()
            );
        }
    }

    /// A JSONL realm keeps its session documents in its WholeBlob runtime
    /// store: the doctor counts there the documents with their own late
    /// entry, a committed body and a run's provisional candidate body, and a
    /// realm without one has no such finding.
    #[tokio::test]
    async fn runtime_store_documents_with_their_own_late_instruction_entry_are_counted() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "jsonl-late-entries", "jsonl");
        let db_path = realm_dir.join("runtime.sqlite3");
        let plain_id = Session::new().id().clone();
        let late_id = Session::new().id().clone();
        let candidate_id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE runtime_whole_blob_authority (
                    runtime_id TEXT PRIMARY KEY, authority_version INTEGER, session_id TEXT,
                    store_revision INTEGER, blob_sha256 TEXT);
                 CREATE TABLE runtime_whole_blob_bodies (
                    blob_sha256 TEXT PRIMARY KEY, session_snapshot BLOB);
                 CREATE TABLE runtime_whole_blob_provisional_tails (
                    runtime_id TEXT PRIMARY KEY, session_id TEXT, candidate_blob_sha256 TEXT);",
            )
            .unwrap();
            let body = |id: &SessionId, rows: Vec<serde_json::Value>| {
                let document = serde_json::to_vec(&serde_json::json!({
                    "id": id, "version": 5,
                    "messages": rows,
                    "metadata": metadata_naming("gemini", "gemini-3.5-flash"),
                }))
                .unwrap();
                let blob = whole_blob_row_digest(&document);
                conn.execute(
                    "INSERT INTO runtime_whole_blob_bodies (blob_sha256, session_snapshot) VALUES (?1, ?2)",
                    rusqlite::params![blob, document],
                ).unwrap();
                blob
            };
            let committed = |id: &SessionId, blob: &str| {
                conn.execute(
                    "INSERT INTO runtime_whole_blob_authority (runtime_id, authority_version, \
                     session_id, store_revision, blob_sha256) VALUES (?1, 1, ?2, 1, ?3)",
                    rusqlite::params![format!("rt:session:{id}"), id.to_string(), blob],
                )
                .unwrap();
            };
            // A committed body with the entry ahead of the conversation.
            committed(
                &plain_id,
                &body(
                    &plain_id,
                    vec![
                        prompt_row(),
                        instruction_entry_row(&plain_id),
                        question_row(),
                    ],
                ),
            );
            // A committed body with its own late entry.
            committed(
                &late_id,
                &body(
                    &late_id,
                    vec![
                        prompt_row(),
                        question_row(),
                        instruction_entry_row(&late_id),
                    ],
                ),
            );
            // Only the candidate, not its committed base, has a late entry.
            committed(
                &candidate_id,
                &body(&candidate_id, vec![prompt_row(), question_row()]),
            );
            let candidate = body(
                &candidate_id,
                vec![
                    prompt_row(),
                    question_row(),
                    instruction_entry_row(&candidate_id),
                ],
            );
            conn.execute(
                "INSERT INTO runtime_whole_blob_provisional_tails (runtime_id, session_id, \
                 candidate_blob_sha256) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    format!("rt:session:{candidate_id}"),
                    candidate_id.to_string(),
                    candidate
                ],
            )
            .unwrap();
        }
        // A realm whose only session holds no late entry.
        let quiet_dir = write_manifest(&root, "no-late-entries", "sqlite");
        let quiet_db = quiet_dir.join("sessions.sqlite3");
        {
            let mut conn = Connection::open(&quiet_db).unwrap();
            conn.execute_batch(SESSIONS_DDL).unwrap();
            let document = serde_json::json!({
                "version": 5,
                "messages": [prompt_row(), instruction_entry_row(&plain_id), question_row()],
            });
            conn.execute(
                "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
                 total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, 3, 0, '{}', ?2)",
                rusqlite::params![plain_id.to_string(), document.to_string().into_bytes()],
            )
            .unwrap();
            let tx = conn.transaction().unwrap();
            assert_eq!(
                operator_instruction_entry_after_conversation_sessions(&tx).unwrap(),
                LateEntryCensus::default(),
                "the quiet database has a measured zero, not an unreadable session"
            );
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        assert!(
            diagnosis.findings.iter().any(|finding| {
                finding.code == FINDING_OPERATOR_INSTRUCTION_ENVELOPE
                    && finding.realm.as_deref() == Some("no-late-entries")
                    && finding.path.as_deref() == Some(quiet_db.as_path())
            }),
            "the doctor must have visited the quiet database's version-5 document"
        );
        assert!(
            !diagnosis.findings.iter().any(|finding| {
                finding.realm.as_deref() == Some("no-late-entries")
                    && finding.path.as_deref() == Some(quiet_db.as_path())
                    && finding.code == FINDING_STORAGE_CENSUS_UNMEASURED
                    && finding.message.starts_with(
                        "could not count the sessions that hold their own operator-instruction entry after a conversation row",
                    )
            }),
            "the doctor reported an unmeasured late-entry census for the quiet database: {:#?}",
            diagnosis.findings
        );

        let found: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|finding| finding.code == FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION)
            .collect();
        assert_eq!(
            found.len(),
            1,
            "one finding, for the realm that holds late entries"
        );
        let listed = found[0];
        assert_eq!(listed.realm.as_deref(), Some("jsonl-late-entries"));
        assert_eq!(listed.path.as_deref(), Some(db_path.as_path()));
        assert!(
            listed.message.contains("1 session(s) hold their own"),
            "{}",
            listed.message
        );
        assert!(
            listed
                .message
                .contains("1 session(s) have provisional content"),
            "{}",
            listed.message
        );
        assert!(listed.message.contains(&late_id.to_string()));
        assert!(listed.message.contains(&candidate_id.to_string()));
        assert!(
            !listed.message.contains(&plain_id.to_string()),
            "an entry ahead of the conversation is not counted: {}",
            listed.message
        );
    }

    /// A JSONL realm keeps its session documents in its WholeBlob runtime
    /// store: the doctor lists the documents there written at the
    /// operator-instruction envelope (a committed body, and a run's
    /// provisional candidate body), and the finding says which realm kinds
    /// the census covers.
    #[tokio::test]
    async fn runtime_store_documents_at_the_operator_instruction_envelope_are_listed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "jsonl-envelopes", "jsonl");
        let db_path = realm_dir.join("runtime.sqlite3");
        let plain_id = Session::new().id().clone();
        let instructed_id = Session::new().id().clone();
        let candidate_id = Session::new().id().clone();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE runtime_whole_blob_authority (
                    runtime_id TEXT PRIMARY KEY, authority_version INTEGER, session_id TEXT,
                    store_revision INTEGER, blob_sha256 TEXT);
                 CREATE TABLE runtime_whole_blob_bodies (
                    blob_sha256 TEXT PRIMARY KEY, session_snapshot BLOB);
                 CREATE TABLE runtime_whole_blob_provisional_tails (
                    runtime_id TEXT PRIMARY KEY, session_id TEXT, candidate_blob_sha256 TEXT);",
            )
            .unwrap();
            let body = |id: &SessionId, version: u32| {
                let document = serde_json::to_vec(
                    &serde_json::json!({"id": id, "version": version, "messages": []}),
                )
                .unwrap();
                let blob = whole_blob_row_digest(&document);
                conn.execute(
                    "INSERT INTO runtime_whole_blob_bodies (blob_sha256, session_snapshot) VALUES (?1, ?2)",
                    rusqlite::params![blob, document],
                ).unwrap();
                blob
            };
            // Committed bodies: one at the baseline envelope, one at 5, and
            // one at the baseline whose run left a candidate at 5.
            for (id, version) in [(&plain_id, 4), (&instructed_id, 5), (&candidate_id, 4)] {
                let blob = body(id, version);
                conn.execute(
                    "INSERT INTO runtime_whole_blob_authority (runtime_id, authority_version, \
                     session_id, store_revision, blob_sha256) VALUES (?1, 1, ?2, 1, ?3)",
                    rusqlite::params![format!("rt:session:{id}"), id.to_string(), blob],
                )
                .unwrap();
            }
            let candidate = body(&candidate_id, 5);
            conn.execute(
                "INSERT INTO runtime_whole_blob_provisional_tails (runtime_id, session_id, \
                 candidate_blob_sha256) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    format!("rt:session:{candidate_id}"),
                    candidate_id.to_string(),
                    candidate
                ],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = finding(&diagnosis, FINDING_OPERATOR_INSTRUCTION_ENVELOPE)
            .expect("operator-instruction envelope finding");
        assert_eq!(listed.severity, FindingSeverity::Info);
        assert_eq!(listed.realm.as_deref(), Some("jsonl-envelopes"));
        assert_eq!(listed.path.as_deref(), Some(db_path.as_path()));
        assert!(
            listed.message.contains("2 session(s)"),
            "{}",
            listed.message
        );
        assert!(listed.message.contains(&instructed_id.to_string()));
        assert!(listed.message.contains(&candidate_id.to_string()));
        assert!(
            !listed.message.contains(&plain_id.to_string()),
            "a session at the baseline envelope is not listed: {}",
            listed.message
        );
        assert!(
            listed.message.contains("host-store realms"),
            "the finding says which realm kinds the census covers: {}",
            listed.message
        );
    }

    /// A runtime store's committed boundary head carries the envelope of the
    /// head it committed: the census lists a session whose boundary head is
    /// at the operator-instruction envelope, and only that one, through the
    /// public census reader a Meta state directory's doctor shares.
    ///
    /// RED on the old tree: the census does not read boundary heads.
    #[tokio::test]
    async fn committed_boundary_heads_at_the_operator_instruction_envelope_are_listed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "boundary-envelopes", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let plain_id = Session::new().id().clone();
        let instructed_id = Session::new().id().clone();
        let envelope =
            meerkat_core::generated::session_persistence_version_authority::session_envelope_version_for_document(
                true,
            );
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE runtime_session_authority (
                    runtime_id TEXT PRIMARY KEY, authority_version INTEGER, session_id TEXT,
                    store_revision INTEGER, boundary_head_json BLOB,
                    committed_head_token TEXT)",
            )
            .unwrap();
            for (id, version) in [(&plain_id, envelope - 1), (&instructed_id, envelope)] {
                let head = format!(r#"{{"id":"{id}","version":{version},"message_count":0}}"#);
                conn.execute(
                    "INSERT INTO runtime_session_authority (runtime_id, authority_version, \
                     session_id, store_revision, boundary_head_json, committed_head_token) \
                     VALUES (?1, 1, ?2, 1, ?3, 'token')",
                    rusqlite::params![format!("rt:session:{id}"), id.to_string(), head.as_bytes()],
                )
                .unwrap();
            }
        }

        let census = {
            let conn = meerkat_sqlite::open(&db_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
                .unwrap();
            operator_instruction_envelope_sessions(&conn).unwrap()
        };
        assert_eq!(
            census,
            BTreeSet::from([instructed_id.to_string()]),
            "only the session whose boundary head is at envelope {envelope}"
        );

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;
        let listed = finding(&diagnosis, FINDING_OPERATOR_INSTRUCTION_ENVELOPE)
            .expect("operator-instruction envelope finding");
        assert_eq!(listed.severity, FindingSeverity::Info);
        assert!(
            listed.message.contains("1 session(s)"),
            "{}",
            listed.message
        );
        assert!(listed.message.contains(&instructed_id.to_string()));
        assert!(!listed.message.contains(&plain_id.to_string()));

        // The envelope can be counted without materializing a boundary. The
        // late-entry census cannot: it must name the first unread boundary,
        // never give an empty or partial count for this database.
        #[cfg(not(feature = "sqlite"))]
        assert_census_names_unresolved(
            &diagnosis,
            std::cmp::min(&plain_id, &instructed_id),
            "reading runtime boundaries requires the sqlite store feature",
        );
    }

    /// Before a rollback an operator needs the mobs a release without
    /// operator instructions refuses: the doctor counts the events each mob
    /// journal holds at the operator-instruction mob event schema, and says
    /// nothing about a mob that never recorded one.
    #[tokio::test]
    async fn mob_journals_with_operator_instruction_events_are_listed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "mob-events", "sqlite");
        let mobs = realm_dir.join("mobs");
        std::fs::create_dir_all(&mobs).unwrap();
        let instructed = mobs.join("instructed.db");
        let plain = mobs.join("plain.db");
        let write_events = |path: &Path, versions: &[u32]| {
            let conn = Connection::open(path).unwrap();
            conn.execute_batch(
                "CREATE TABLE mob_events (
                    cursor INTEGER PRIMARY KEY, mob_id TEXT, event_json BLOB NOT NULL)",
            )
            .unwrap();
            for (index, version) in versions.iter().enumerate() {
                let stored = format!(r#"{{"schema_version":{version},"event":{{}}}}"#);
                conn.execute(
                    "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, 'mob', ?2)",
                    rusqlite::params![index as i64 + 1, stored.as_bytes()],
                )
                .unwrap();
            }
        };
        let schema = meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION;
        write_events(&instructed, &[9, schema]);
        write_events(&plain, &[9, 9]);

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let listed = diagnosis
            .findings
            .iter()
            .filter(|finding| finding.code == FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS)
            .collect::<Vec<_>>();
        assert_eq!(
            listed.len(),
            1,
            "only the mob with such events: {diagnosis:?}"
        );
        let listed = listed[0];
        assert_eq!(listed.severity, FindingSeverity::Info);
        assert_eq!(listed.realm.as_deref(), Some("mob-events"));
        assert_eq!(listed.path.as_deref(), Some(instructed.as_path()));
        assert!(
            listed
                .message
                .contains(&format!("1 event(s) at mob event schema {schema}")),
            "{}",
            listed.message
        );
        assert!(
            listed.message.contains(
                "Core 0.9.7 and 0.9.8 stop restoring every mob of this realm at this journal"
            ) && listed.message.contains("before a downgrade"),
            "the finding names the realm-wide refusal and the step before a downgrade: {}",
            listed.message
        );
    }

    /// A mob journal whose operator instruction records are past what a
    /// release before 0.9.15 serves in one mob is listed with its totals:
    /// more than 64 records, or more than 1 MiB of Active bodies over all
    /// of them. A revoked record keeps its slot and holds no bytes, a new
    /// revision of a slot counts once at its last bytes, a reset clears the
    /// totals, and a mob at 64 records and exactly 1 MiB is not listed.
    #[tokio::test]
    async fn mobs_past_the_operator_instruction_totals_of_earlier_releases_are_listed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "mob-records", "sqlite");
        let mobs = realm_dir.join("mobs");
        std::fs::create_dir_all(&mobs).unwrap();
        let committed = |key: &str, revision: u64, body_bytes: u64| {
            let effect = if body_bytes == 0 { "absent" } else { "active" };
            format!(
                r#"{{"schema_version":10,"event":{{"cursor":0,"mob_id":"mob","kind":{{"type":"operator_instruction_committed","slot":{{"namespace":"agents","key":"{key}"}},"revision":{revision},"effect":"{effect}","body_bytes":{body_bytes},"target":{{"kind":"member","agent_identity":"{key}"}},"generation":1}}}}}}"#
            )
        };
        let reset = r#"{"schema_version":9,"event":{"kind":{"type":"mob_reset"}}}"#.to_string();
        let write_events = |path: &Path, events: &[String]| {
            let conn = Connection::open(path).unwrap();
            conn.execute_batch(
                "CREATE TABLE mob_events (
                    cursor INTEGER PRIMARY KEY, mob_id TEXT, event_json BLOB NOT NULL)",
            )
            .unwrap();
            for (index, stored) in events.iter().enumerate() {
                conn.execute(
                    "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, 'mob', ?2)",
                    rusqlite::params![index as i64 + 1, stored.as_bytes()],
                )
                .unwrap();
            }
        };
        let records = |count: usize, revision: u64, body_bytes: u64| {
            (0..count)
                .map(|index| committed(&format!("agent-{index:03}"), revision, body_bytes))
                .collect::<Vec<_>>()
        };
        // 70 records of 10 bytes; ten of them written again at 20 bytes and
        // one of those then revoked.
        let many = mobs.join("many.db");
        let mut events = records(70, 1, 10);
        events.extend(records(10, 2, 20));
        events.push(committed("agent-000", 3, 0));
        write_events(&many, &events);
        // Exactly 64 records and exactly 1 MiB of Active bodies.
        let at_limit = mobs.join("at-limit.db");
        write_events(&at_limit, &records(64, 1, 16_384));
        // 70 records, a reset, then 3.
        let reset_mob = mobs.join("reset.db");
        let mut events = records(70, 1, 10);
        events.push(reset);
        events.extend(records(3, 1, 10));
        write_events(&reset_mob, &events);
        // Five records whose Active bodies pass 1 MiB together.
        let heavy = mobs.join("heavy.db");
        write_events(&heavy, &records(5, 1, 262_144));

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let mut listed = diagnosis
            .findings
            .iter()
            .filter(|finding| finding.code == FINDING_OPERATOR_INSTRUCTION_MOB_TOTALS)
            .collect::<Vec<_>>();
        listed.sort_by_key(|finding| finding.path.clone());
        assert_eq!(
            listed
                .iter()
                .map(|finding| finding.path.as_deref())
                .collect::<Vec<_>>(),
            vec![Some(heavy.as_path()), Some(many.as_path())],
            "only the mob past 64 records and the mob past 1 MiB: {diagnosis:?}"
        );
        for finding in &listed {
            assert_eq!(finding.severity, FindingSeverity::Info);
            assert_eq!(finding.realm.as_deref(), Some("mob-records"));
            assert!(
                finding.message.contains("a release before 0.9.15")
                    && finding.message.contains("every spawn and every flow run")
                    && finding.message.contains("before a downgrade"),
                "the finding names the releases, what they refuse and the step before a \
                 downgrade: {}",
                finding.message
            );
        }
        let (heavy_finding, many_finding) = (listed[0], listed[1]);
        // 69 Active records: 9 at 20 bytes, 60 at 10 bytes; one revoked.
        assert!(
            many_finding.message.contains(
                "the mob holds 70 operator instruction records with 780 bytes of Active bodies"
            ) && many_finding
                .message
                .contains("delivery is refused by its session"),
            "past 64 records the deliveries are refused too: {}",
            many_finding.message
        );
        assert!(
            heavy_finding.message.contains(
                "the mob holds 5 operator instruction records with 1310720 bytes of Active bodies"
            ) && !heavy_finding
                .message
                .contains("delivery is refused by its session"),
            "within 64 records the member sessions still take their snapshots: {}",
            heavy_finding.message
        );
    }

    #[tokio::test]
    async fn headless_strand_rows_are_not_misread_as_inline_history() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "midmint", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        // `append_messages` lands strand rows in one transaction and
        // `save_head` mints the head row in a later one
        // (crates/meerkat-store/src/sqlite_store.rs), so a session legitimately
        // holds strand rows and no head row — and no `sessions.session_json`
        // row at all. Enough mass that the old mass-alone arm would have
        // fired.
        let headless_id = Session::new().id().clone();
        let headless_message = strand_message(512 * 1024);
        // A genuinely oversized head-canonical neighbour: the head-less
        // session must not dilute or join its ratio findings.
        let oversized_id = Session::new().id().clone();
        let oversized_message = strand_message(64 * 1024);
        {
            let conn = head_canonical_db(&db_path);
            for seq in 0..4 {
                insert_strand_row(&conn, &headless_id, "root", seq, &headless_message);
            }
            insert_head(&conn, &oversized_id, "root", 4);
            for seq in 0..4 {
                insert_strand_row(&conn, &oversized_id, "root", seq, &oversized_message);
            }
            for revision in 0..6u64 {
                for seq in 0..4 {
                    insert_strand_row(
                        &conn,
                        &oversized_id,
                        &format!("rewrite:{revision}"),
                        seq,
                        &oversized_message,
                    );
                }
            }
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        // The head-less session's bytes live in `session_strand_messages`;
        // no finding may place them — or anything else — in an inline
        // document it does not have.
        assert!(
            !diagnosis
                .findings
                .iter()
                .any(|f| f.message.contains("inline in sessions.session_json")),
            "{diagnosis:?}"
        );
        assert!(
            !diagnosis.findings.iter().any(|f| {
                f.code == FINDING_TRANSCRIPT_HISTORY_OVERSIZED
                    && f.message.contains(&headless_id.to_string())
            }),
            "an unknowable live-or-retained split must not be reported as a \
             measured ratio: {diagnosis:?}"
        );

        // The genuinely oversized neighbour still warns, in its real
        // location, and the summary counts the head-less session as
        // excluded rather than measured-and-healthy.
        let per_session = diagnosis
            .findings
            .iter()
            .find(|f| {
                f.code == FINDING_TRANSCRIPT_HISTORY_OVERSIZED
                    && f.message.contains(&oversized_id.to_string())
            })
            .expect("head-canonical footprint finding");
        assert!(
            per_session
                .message
                .contains("session_strand_messages + session_rewrites"),
            "{}",
            per_session.message
        );
        let summary = diagnosis
            .findings
            .iter()
            .find(|f| {
                f.code == FINDING_TRANSCRIPT_HISTORY_OVERSIZED
                    && f.message.contains("measured session(s) exceed")
            })
            .expect("database-wide summary finding");
        assert!(
            summary.message.contains("1 of 1 measured session(s)"),
            "{}",
            summary.message
        );
        assert!(
            summary.message.contains("1 head-less strand session(s)"),
            "{}",
            summary.message
        );

        // Not silently healthy either: the strand pool carries the rows as
        // unclassified, and the census says the footprint is unknown.
        let pool = finding(&diagnosis, FINDING_STRAND_DUPLICATION_RECLAIMABLE)
            .expect("strand pool finding");
        let unclassified_clause = format!(
            "4 row(s) / {} belong to sessions with no usable `session_heads` row",
            format_bytes(4 * headless_message.len() as u64)
        );
        assert!(
            pool.message.contains(&unclassified_clause),
            "{}",
            pool.message
        );
        let unmeasured =
            finding(&diagnosis, FINDING_STORAGE_CENSUS_UNMEASURED).expect("census gap finding");
        assert!(
            unmeasured
                .message
                .contains("could not classify 1 session(s) holding strand rows"),
            "{}",
            unmeasured.message
        );
        assert!(
            unmeasured.message.contains("UNKNOWN"),
            "{}",
            unmeasured.message
        );
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
    }

    #[tokio::test]
    async fn spliced_away_strands_still_count_as_retained_revisions() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let realm_dir = write_manifest(&root, "spliced", "sqlite");
        let db_path = realm_dir.join("sessions.sqlite3");
        let id = Session::new().id().clone();
        let live = strand_message(1024);
        let retained = strand_message(512 * 1024);
        {
            let conn = head_canonical_db(&db_path);
            insert_head(&conn, &id, "root", 1);
            insert_strand_row(&conn, &id, "root", 0, &live);
            for seq in 0..3 {
                insert_strand_row(&conn, &id, "rewrite:0", seq, &retained);
            }
            // A revision spliced away entirely: it survives only as a
            // supersession link, with no row of its own.
            conn.execute(
                "INSERT INTO session_strand_links (session_id, strand, successor, strand_len, \
                 splice_start, splice_end, successor_end, created_at_ms) \
                 VALUES (?1, 'rewrite:1', 'root', 1, 0, 0, 1, 0)",
                rusqlite::params![id.to_string()],
            )
            .unwrap();
        }

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        let per_session = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_TRANSCRIPT_HISTORY_OVERSIZED)
            .expect("per-session footprint finding");
        assert!(
            per_session
                .message
                .contains("2 retained revision strand(s) and 0 rewrite commit(s)"),
            "the link-only revision must be counted: {}",
            per_session.message
        );
        let pool = finding(&diagnosis, FINDING_STRAND_DUPLICATION_RECLAIMABLE)
            .expect("strand pool finding");
        assert!(
            pool.message
                .contains("1 `session_strand_links` supersession row(s)"),
            "{}",
            pool.message
        );
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
    }

    #[tokio::test]
    async fn empty_and_absent_session_stores_produce_no_census_findings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        let empty_dir = write_manifest(&root, "empty", "sqlite");
        drop(head_canonical_db(&empty_dir.join("sessions.sqlite3")));
        // A realm with no session database at all.
        write_manifest(&root, "absent", "sqlite");

        let diagnosis = diagnose_disk_roots(&scope(&[&root])).await;

        for code in [
            FINDING_TRANSCRIPT_HISTORY_OVERSIZED,
            FINDING_STRAND_DUPLICATION_RECLAIMABLE,
            FINDING_FROZEN_BLOB_ARCHIVE_RECLAIMABLE,
            FINDING_STORAGE_CENSUS_UNMEASURED,
        ] {
            assert!(!codes(&diagnosis).contains(&code), "{code}: {diagnosis:?}");
        }
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
        assert_eq!(diagnosis.inventory.len(), 2);
    }

    #[tokio::test]
    async fn disk_storage_migrator_delegates() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("realms");
        write_manifest(&root, "seam", "sqlite");
        let migrator = DiskStorageMigrator;
        let diagnosis = migrator
            .diagnose(&scope(&[&root]))
            .await
            .expect("diagnose never fails on disk");
        assert_eq!(diagnosis.inventory.len(), 1);
        assert_eq!(diagnosis.inventory[0].realm, "seam");
    }
}
