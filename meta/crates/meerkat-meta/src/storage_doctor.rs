//! Read-only storage diagnosis for Meta state directories (Phase M1 of the
//! storage unification arc).
//!
//! Meta's side of the [`StorageMigrator`] diagnose seam: the same
//! shape-stable [`StorageDiagnosis`] report `rkat storage doctor` renders,
//! produced over a Meta gateway state directory instead of a Meerkat realm
//! root. Exposed gateway-natively as the `meta/storage/doctor` RPC and a
//! console read method, because many Meta deployments have no `rkat` CLI on
//! the box.
//!
//! # Safety contract — safe against a live gateway
//!
//! - never opens `Primary`-profile connections — only
//!   [`meerkat_sqlite::ConnectionProfile::ReadOnly`] opens and raw `SELECT`s;
//! - its own calls create no file or directory; a read-only open of a
//!   database in WAL mode can create or update that database's `-wal` and
//!   `-shm` files;
//! - never runs the schema ledger (versions are read with
//!   [`meerkat_sqlite::domain_version`], nothing is applied);
//! - reads **only** the roots named in the [`DiagnoseScope`] — no ambient
//!   `$XDG_STATE_HOME`/`$HOME` resolution. An operator diagnosing the
//!   `meta_gateway` XDG home (peer key, runtime registry) passes it as a
//!   root explicitly.
//!
//! # Fault tolerance
//!
//! Per-entry: one unreadable database yields a finding for that file and
//! never aborts the sweep.
//!
//! # Scope semantics
//!
//! Each `state_roots` entry is one Meta state directory (a gateway
//! `persistent_state` / `store_path` dir). Meta state dirs are not
//! realm-keyed; `DiagnoseScope::realm` is honored as an *identity* filter on
//! the continuity checkpoint-evidence census and the continuity half of the
//! session-format census, and ignored elsewhere (the sessions and runtime
//! halves census stores that carry no identity column).
//!
//! # Session-format census
//!
//! What each session-bearing store actually CONTAINS, per session:
//! representation authority (whole-blob vs head-canonical), checkpoint-stamp
//! schema, and transcript-history witness format. Purely descriptive — the
//! doctor reports the format a document is written in, never a verdict about
//! which binary can open it (there is no supported downgrade path; a store
//! written by this release is read by this release).
//!
//! The censused stores are the meerkat session store, the continuity store,
//! and the meerkat runtime store's retained `runtime_session_snapshots` (a
//! full-envelope session copy kept across restarts and decoded on the
//! authoritative resume path). Classification is by minimal
//! raw-JSON field parses, never by decoding whole `Session`s (decoding runs
//! validation and can refuse; a refusing document is itself a reportable
//! fact, carried with its error string). [`DoctorOptions::verbose`] adds one
//! finding per censused session.
//!
//! # Rollback census
//!
//! What a rollback of the directory to a release on Core 0.9.8 or earlier
//! (Meta 0.9.7 or earlier) does not read, counted read-only by Core's own
//! rules, so the counts are the ones Core's reads take:
//!
//! - [`FINDING_OPERATOR_INSTRUCTION_ENVELOPE`]: the sessions of
//!   `runtime.sqlite` written at the operator-instruction session envelope
//!   (`meerkat_store::doctor::operator_instruction_envelope_sessions`);
//! - [`FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS`]: the events at the
//!   operator-instruction mob event schema in the directory's own mob
//!   journal and in each child mob's journal under `mobs/`
//!   (`meerkat_store::doctor::operator_instruction_mob_events`);
//! - [`FINDING_IDENTITY_STORE_ROWS`]: the identity-store rows of schema
//!   version 2 and later in the same mob stores
//!   (`meerkat_mob::MobStorage::read_identity_record_rows`).
//!
//! And what a host counts before going back to any earlier release:
//!
//! - [`FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION`]: the sessions
//!   of `runtime.sqlite` whose stored transcript holds the session's own
//!   operator-instruction entry after a conversation row
//!   (`meerkat_store::doctor::operator_instruction_entry_after_conversation_sessions`),
//!   with the models their stored metadata names. An earlier release refuses
//!   to resume such a session when its model takes a system instruction only
//!   ahead of the conversation. The store records no model capability, so
//!   the count names the models and cannot tell which of the sessions such
//!   a release refuses.
//!
//! Each census reports one finding for the state directory (its `path`) with
//! the total, 0 included, and one more for each file that counts above 0 or
//! could not be counted (its `path` is that file). Every finding is Info and
//! carries counts only, never a session id, an identity or a mob name, so the
//! census never fails the doctor. The census ignores the identity filter:
//! these stores carry no identity column it could narrow by.
//!
//! The read of the identity-store rows also counts, for the same mob
//! stores, the rows that hold a tool choice of their own and the rows this
//! build cannot read, for which that is not known
//! ([`FINDING_IDENTITY_TOOL_CHOICES`]): one finding for the state directory
//! with the two totals, 0 included, and one for each mob store that holds
//! identity-store rows. It names no rollback target: it is a count of what
//! the stores hold.
//!
//! One more census belongs to a later rollback target, a release from
//! before a gateway hosted mobs beside its launch mob:
//!
//! - [`FINDING_HOST_CREATED_MOBS`]: the mob stores under `mobs/` whose mob
//!   the host created (`meerkat_mob::MobStorage::read_creation_provenance`).
//!   Such a release restores each of them as a plain mob, without Meta's
//!   identity plane. A mob any host created with no caller session counts:
//!   one `meta/mobs/create` made, and one an embedding host created itself,
//!   also in an earlier release. A store whose mob was destroyed holds no
//!   mob and is not counted. A store that predates creation records (one an
//!   earlier release wrote that no later one has opened for writing since)
//!   records nowhere who created its mob: it has a finding of its own that
//!   says so and makes the total partial.
//!
//! It reports the same way: one finding for the state directory with the
//! total, 0 included, and one for each such store or store that could not
//! be read, all Info. Its messages carry counts only; a store's finding
//! has the store's file as its `path`, and that file's name carries the
//! mob's id.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use meerkat_core::Session;
use meerkat_core::storage_diagnostics::{
    DatabaseInventory, DiagnoseScope, FindingSeverity, StorageDiagnosis, StorageDiagnosticsError,
    StorageFinding, StorageInventoryEntry, StorageMigrator,
};
use meerkat_sqlite::JsonColumnBytes;
use rusqlite::Connection;

use crate::auth::GATEWAY_PEER_KEY_FILE;
use crate::blob_store::is_valid_blob_id_value;
use crate::identity_first::{FirstBootManifest, FirstBootRowState};
use crate::schedule_wiring::SCHEDULE_STORE_FILE;
use crate::storage_health::ResolvedStorageSummary;
use crate::workgraph_admission::WORKGRAPH_ADMISSION_SIDECAR_FILE;
use crate::workgraph_wiring::WORKGRAPH_STORE_FILE;

// Stable kebab-case finding codes (shape-stable: never renamed). Codes shared
// with `meerkat_store::doctor` keep its exact spelling so mixed reports
// aggregate cleanly.
/// Two (or more) spellings of the same database exist in one state directory
/// (`sessions.db` beside `sessions.sqlite`, `continuity.db` beside
/// `identity_continuity.sqlite`, `agent-memory/` beside
/// `agent-memory-sqlite/`, ...) — the Meta split-brain census.
pub const FINDING_FILE_NAME_TWINS: &str = "file-name-twins";
/// An existing database file with no migration ledger (pre-M3; expected).
pub const FINDING_NO_SCHEMA_LEDGER: &str = "no-schema-ledger";
/// A database file that exists but contains no tables.
pub const FINDING_EMPTY_DATABASE_SHELL: &str = "empty-database-shell";
/// A database file that cannot be opened or queried read-only.
pub const FINDING_DATABASE_UNREADABLE: &str = "database-unreadable";
/// Continuity session documents still in the released 0.8.10 envelope,
/// awaiting their one-time import (finding is per identity). The 0.8.11
/// reset deleted the embedded checkpoint vocabulary; released documents are
/// interpretable only through the explicit one-time importer.
pub const FINDING_RELEASED_0810_CONTINUITY_SNAPSHOTS: &str = "released-0810-continuity-snapshots";
/// A head-canonical continuity session whose head or strand rows fail to
/// materialize into the document restore would load (corrupted rows or a
/// head/strand mismatch; restore rejects it).
pub const FINDING_CONTINUITY_HEAD_MATERIALIZATION_FAILED: &str =
    "continuity-head-materialization-failed";
/// Continuity snapshot payloads that do not decode as a session document.
pub const FINDING_CONTINUITY_SNAPSHOT_UNDECODABLE: &str = "continuity-snapshot-undecodable";

/// Released 0.8.10 metadata key spellings, frozen locally for the raw-JSON
/// censuses. meerkat 0.8.11 deleted the typed checkpoint vocabulary, but the
/// strings still exist inside stored released documents and remain census
/// evidence until their one-time import.
const RELEASED_CHECKPOINT_STAMP_KEY: &str = "session_checkpoint_stamp_v1";
const RELEASED_TRANSCRIPT_HISTORY_WITNESS_KEY: &str =
    "session_transcript_history_checkpoint_digest_v1";
/// `session_snapshots` rows shadowed by a head-canonical session
/// (`continuity_session_heads`): frozen migration archives that are never
/// read or written again. Inventory-grade — they are dead weight until
/// pruned, not a fault.
pub const FINDING_CONTINUITY_ARCHIVED_SNAPSHOT: &str = "continuity-archived-snapshot";
/// The session-format census over one session-bearing database: totals per
/// representation authority, checkpoint-stamp schema, and
/// transcript-history witness format. Info when every censused session
/// classified; warning once any document's format evidence is malformed or
/// unparseable (a fault in the stored evidence, not a version judgment).
pub const FINDING_STORAGE_COMPAT_CENSUS: &str = "storage-compat-census";
/// One censused session's format row ([`DoctorOptions::verbose`] only):
/// owning store, representation authority, stamp schema, witness format.
pub const FINDING_STORAGE_COMPAT_SESSION: &str = "storage-compat-session";
/// A session document that refused the minimal session-format parse; the
/// error string is the reportable fact and the session censuses as
/// format-unknown.
pub const FINDING_STORAGE_COMPAT_SESSION_UNREADABLE: &str = "storage-compat-session-unreadable";
/// Coverage statement for retained recovery state: meta stores persist no
/// held-for-recovery or quarantine markers, so meerkat-side holds surface in
/// this report only as session load/decode findings, never as a stored-state
/// census.
pub const FINDING_RECOVERY_HOLD_CENSUS: &str = "recovery-hold-census";
/// A console frame references a blob object missing from the blob root.
pub const FINDING_DANGLING_CONSOLE_BLOB_REFERENCE: &str = "dangling-console-blob-reference";
/// Blob objects still stored in the legacy sharded FS layout
/// (`<blobs>/<first-2-hex>/<key>.json`), readable only through the legacy
/// fallback until a migration moves them.
pub const FINDING_LEGACY_FS_BLOBS: &str = "legacy-fs-blobs";
/// The blob root directory (inventory-grade, with object counts).
pub const FINDING_BLOB_ROOT: &str = "blob-root";
/// The gateway peer-key file (`peer_key.ed25519`) is present in this root.
pub const FINDING_PEER_KEY_FILE: &str = "peer-key-file";
/// The gateway runtime registry (`tux-runtimes.json`) is present in this
/// root.
pub const FINDING_RUNTIME_REGISTRY: &str = "runtime-registry";
/// The workgraph admission sidecar lock database is present.
pub const FINDING_WORKGRAPH_ADMISSION_SIDECAR: &str = "workgraph-admission-sidecar";
/// A `*.mfence` maintenance-fence lock file, or its `*.mpresence`
/// presence-lock sibling (created by connections kept open between
/// operations and by maintenance at every database it fences).
pub const FINDING_MAINTENANCE_FENCE_LOCK: &str = "maintenance-fence-lock";
/// The state directory's runtime lock file ([`STATE_DIR_LOCK_FILE_NAME`]),
/// through which one Meta runtime holds the directory. Inventory, never a
/// leftover: it stays in place between runs.
///
/// [`STATE_DIR_LOCK_FILE_NAME`]: crate::storage_layout::STATE_DIR_LOCK_FILE_NAME
pub const FINDING_STATE_DIR_LOCK: &str = "state-dir-lock";
/// A `*.pre-<version>-<timestamp>` migration backup artifact.
pub const FINDING_BACKUP_ARTIFACT: &str = "backup-artifact";
/// A `*.corrupt-<timestamp>` quarantined corrupt file.
pub const FINDING_QUARANTINE_ARTIFACT: &str = "quarantine-artifact";
/// H1 durability resolution of the blob slot (live runtime only).
pub const FINDING_BLOB_DURABILITY: &str = "blob-durability";
/// H2 incremental-persistence capability of the session store (live runtime
/// only).
pub const FINDING_SESSION_STORE_INCREMENTAL: &str = "session-store-incremental";
/// Durability-resolution census requires a live runtime handle; a cold
/// directory cannot see composition-time resolution.
pub const FINDING_DURABILITY_CENSUS_UNAVAILABLE: &str = "durability-census-unavailable";
/// A scoped state root does not exist (explicit roots make a typo worth
/// telling the operator about, unlike Meerkat's ambient candidate roots).
pub const FINDING_STATE_ROOT_MISSING: &str = "state-root-missing";
/// The first-boot manifest `storage-migrate-native` left in the state
/// directory cannot be used: the gateway wakes no identity until it
/// reads.
pub const FINDING_FIRST_BOOT_MANIFEST_UNREADABLE: &str = "first-boot-manifest-unreadable";
/// A first-boot manifest row the gateway has not carried out yet, with
/// Core's verdict on it.
pub const FINDING_FIRST_BOOT_ROW_PENDING: &str = "first-boot-row-pending";
/// A principal the Console accepted a token without `exp` for: such a token
/// never expires, and only a session revocation
/// (`meta/console/revoke_sessions`) ends it. One finding per principal,
/// naming the principal only, never a token.
pub const FINDING_CONSOLE_NON_EXPIRING_PRINCIPAL: &str = "console-non-expiring-principal";
/// The Console's session fence record exists but cannot be read.
pub const FINDING_CONSOLE_SESSION_RECORD_UNREADABLE: &str = "console-session-record-unreadable";
/// The rollback census of the sessions in `runtime.sqlite` written at the
/// operator-instruction session envelope, which a release on Core 0.9.8 or
/// earlier refuses (see the module docs' rollback census). Info, counts
/// only. Core's code and census rule, shared with `rkat storage doctor`.
pub const FINDING_OPERATOR_INSTRUCTION_ENVELOPE: &str =
    meerkat_store::doctor::FINDING_OPERATOR_INSTRUCTION_ENVELOPE;
/// The count of the sessions in `runtime.sqlite` whose stored transcript
/// holds the session's own operator-instruction entry after a conversation
/// row, with the models their stored metadata names. An earlier release
/// refuses to resume such a session when its model takes a system
/// instruction only ahead of the conversation, so a host counts them before
/// going back (see the module docs). Info, counts only. Core's code and
/// census rule, shared with `rkat storage doctor`.
pub const FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION: &str =
    meerkat_store::doctor::FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION;
/// The rollback census of the mob events at the operator-instruction mob
/// event schema in the state directory's own mob journal and its child mob
/// journals, which a release on Core 0.9.8 or earlier refuses (see the
/// module docs' rollback census). Info, counts only. Core's code and census
/// rule, shared with `rkat storage doctor`.
pub const FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS: &str =
    meerkat_store::doctor::FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS;
/// The rollback census of the identity-store rows of schema version 2 and
/// later in the state directory's own mob store and its child mob stores,
/// which a release on Core 0.9.8 or earlier does not read (see the module
/// docs' rollback census). Info, counts only. Core's code, shared with
/// `rkat storage doctor`; Core's mob store reader counts the rows.
pub const FINDING_IDENTITY_STORE_ROWS: &str = meerkat_store::doctor::FINDING_IDENTITY_STORE_ROWS;
/// The census of the identity-store rows that hold a tool choice of their
/// own (a store-owned identity's spec whose tool overrides are not empty)
/// in the state directory's own mob store and its child mob stores, and of
/// the rows this build cannot read, for which that is not known (see the
/// module docs). Info, the two counts only. Core's code, shared with
/// `rkat storage doctor`; Core's mob store reader counts the rows.
pub const FINDING_IDENTITY_TOOL_CHOICES: &str =
    meerkat_store::doctor::FINDING_IDENTITY_TOOL_CHOICES;
/// The rollback census of the mobs the host created beside its launch mob:
/// the mob stores under `mobs/` whose creation record names the host. A
/// release from before a gateway hosted such mobs restores each of them as
/// a plain mob, without Meta's identity plane (see the module docs'
/// rollback census). Info, and its messages carry counts only. Core's mob
/// store reader reads who created each mob.
pub const FINDING_HOST_CREATED_MOBS: &str = "host-created-mobs";
/// A realm's memory database whose storage of review-by times is of a later
/// version than this build knows, as a step back from a later release
/// leaves it. Warning: this build reads no time from such storage and
/// writes none to it, and memory goes on working without times. The message
/// names both versions.
pub const FINDING_MEMORY_REVIEW_BY_LATER_VERSION: &str = "memory-review-by-later-version";
/// Internal doctor failure (the sweep task itself failed).
pub const FINDING_DOCTOR_INTERNAL: &str = "doctor-internal";

/// Cap on individually reported dangling console-frame blob references per
/// database; the remainder is summarized in one finding.
const DANGLING_BLOB_REPORT_CAP: usize = 50;

/// Cap on individually reported compat-unreadable session documents per
/// database; the remainder is summarized in one finding.
const COMPAT_UNREADABLE_REPORT_CAP: usize = 50;

/// Lowest checkpoint-stamp schema minted over the FORMAT-3 transcript-history
/// witness (meerkat 0.8.9 introduced both together). Used only to infer a
/// document's witness format when it carries no explicit witness carrier.
const WITNESS_V3_MIN_STAMP_SCHEMA: u64 = 3;

/// Census bucket for evidence that is present but does not minimally parse.
const MALFORMED_CENSUS_KEY: &str = "malformed";

/// The gateway runtime-registry file name (`meta_gateway` XDG home).
/// Duplicated here because the deriving code lives in the gateway binary,
/// not the library.
const RUNTIME_REGISTRY_FILE: &str = "tux-runtimes.json";

/// One database domain with every filename spelling the three surfaces ever
/// used for it (the recon census), plus the ledger domains its owning stores
/// stamp. Two or more spellings existing side by side is the twin finding.
/// Shared with the M6 migrate verb, which reads the same inventory for its
/// ledger matrix.
pub(crate) struct DatabaseFamily {
    pub(crate) name: &'static str,
    pub(crate) spellings: &'static [&'static str],
    pub(crate) ledger_domains: &'static [&'static str],
}

/// The nine top-level databases across builder / `meta_gateway` /
/// `rpc_gateway` spellings, plus the M2 canonical `*.sqlite3` spellings so a
/// post-rename directory diagnosed with this binary censuses cleanly.
pub(crate) const DATABASE_FAMILIES: &[DatabaseFamily] = &[
    DatabaseFamily {
        name: "sessions",
        spellings: &["sessions.db", "sessions.sqlite", "sessions.sqlite3"],
        ledger_domains: &["session-store"],
    },
    DatabaseFamily {
        name: "runtime",
        spellings: &["runtime.sqlite"],
        ledger_domains: &["runtime-store"],
    },
    DatabaseFamily {
        name: "schedule",
        spellings: &[SCHEDULE_STORE_FILE],
        ledger_domains: &["schedule-store"],
    },
    DatabaseFamily {
        name: "workgraph",
        spellings: &[WORKGRAPH_STORE_FILE],
        ledger_domains: &["workgraph"],
    },
    DatabaseFamily {
        name: "workgraph-admission",
        spellings: &[WORKGRAPH_ADMISSION_SIDECAR_FILE],
        ledger_domains: &["meta-workgraph-admission"],
    },
    DatabaseFamily {
        name: "continuity",
        spellings: &[
            "continuity.db",
            "identity_continuity.sqlite",
            "continuity.sqlite3",
        ],
        ledger_domains: &["meta-continuity"],
    },
    DatabaseFamily {
        name: "metadata",
        spellings: &["meta_metadata.sqlite3"],
        ledger_domains: &["meta-metadata"],
    },
    DatabaseFamily {
        name: "console",
        spellings: &["meta_console.sqlite3"],
        ledger_domains: &["meta-console"],
    },
];

/// Agent-memory realm-root spellings: the builder's sqlite stack uses
/// `agent-memory-sqlite/` while `rpc_gateway` uses `agent-memory/` for the
/// same store kind — the third twin pair (a deployment moved between the two
/// surfaces silently orphans its whole memory realm corpus).
pub(crate) const MEMORY_ROOT_SPELLINGS: &[&str] = &["agent-memory", "agent-memory-sqlite"];

/// Ledger domain the per-realm memory databases stamp.
pub(crate) const MEMORY_LEDGER_DOMAIN: &str = "meta-memory";

/// Ledger domain of the review-by times a per-realm memory database may
/// hold beside its memory tables. The store makes it at the first time that
/// is set, never at an open, so a realm file holds it or does not, and both
/// are in order: the inventory names the domain either way, without a
/// version where the file does not hold it.
pub(crate) const MEMORY_REVIEW_BY_LEDGER_DOMAIN: &str = "meta-memory-review-by";

/// The ledger domains of a per-realm memory database, in the order the
/// inventory names them.
pub(crate) const MEMORY_LEDGER_DOMAINS: &[&str] =
    &[MEMORY_LEDGER_DOMAIN, MEMORY_REVIEW_BY_LEDGER_DOMAIN];

/// The name, below a memory root, of the directory that holds the agent
/// memory of the mobs a launch hosts beside its launch mob: one directory
/// per mob directly below it, each a store of its own with the realm files
/// of that mob. A stored contract: a gateway writes it, and the offline
/// tools must find what it wrote. It is the store's own constant, the one
/// a gateway makes the directory from: there is no second text of the name.
pub(crate) use crate::memory::sqlite_store::HOSTED_MOBS_DIR;

/// Whether `name` is the name a gateway gives the directory of a hosted
/// mob: the mob's id with ASCII lowercase letters, digits, `-` and `_` kept
/// and every other byte, a capital letter included, written `%xx` (two
/// lowercase hex digits), so a name holds no capital letter and no `.`.
///
/// Only the name the gateway WRITES for an id is one: a `%xx` of a byte
/// that is kept as it is (`%61` for `a`), or with a capital hex digit
/// (`%2E`), decodes to an id whose directory has another name, so it is no
/// mob's directory. Each mob id has exactly one name, and a name that
/// passes is at most one mob id's (a name whose escapes spell bytes that
/// are no text is no mob id's). No other name below [`HOSTED_MOBS_DIR`]
/// is a store's: not what a release of a mob's memory leaves there until
/// it is removed (its name holds a `.`), and not a directory someone else
/// made.
fn is_hosted_mob_dir_name(name: &str) -> bool {
    fn kept(byte: u8) -> bool {
        matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_')
    }
    fn hex(digit: u8) -> Option<u8> {
        match digit {
            b'0'..=b'9' => Some(digit - b'0'),
            b'a'..=b'f' => Some(digit - b'a' + 10),
            _ => None,
        }
    }
    let mut bytes = name.bytes();
    let mut any = false;
    while let Some(byte) = bytes.next() {
        any = true;
        if kept(byte) {
            continue;
        }
        // An escape the gateway would write: of a byte it does not keep.
        let escaped = (byte == b'%')
            .then(|| Some((hex(bytes.next()?)? << 4) | hex(bytes.next()?)?))
            .flatten();
        if escaped.is_none_or(kept) {
            return false;
        }
    }
    any
}

/// The directories of the memory root `root` that each hold the realm files
/// of one store: the root itself (the launch mob's memory), then each
/// directory directly below `<root>/hosted-mobs.d` whose name is a hosted
/// mob's ([`is_hosted_mob_dir_name`]; the memory of one mob the launch
/// hosts beside its launch mob), sorted. A link is not followed and a file
/// there is no store; no store lies deeper.
///
/// Every place of the offline tools that lists the databases of a memory
/// root, or what lies beside them, lists through here: a database of a
/// hosted mob is inventoried, fenced, opened and reported as the ones
/// directly in the root are.
pub(crate) fn memory_store_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    let hosted = root.join(HOSTED_MOBS_DIR);
    // The directory's own entry is read without following a link, as each
    // entry below it is.
    if !std::fs::symlink_metadata(&hosted).is_ok_and(|metadata| metadata.is_dir()) {
        return dirs;
    }
    let mut of_the_hosted_mobs: Vec<PathBuf> = std::fs::read_dir(&hosted)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(is_hosted_mob_dir_name)
        })
        .map(|entry| entry.path())
        .collect();
    of_the_hosted_mobs.sort();
    dirs.extend(of_the_hosted_mobs);
    dirs
}

/// The realm databases (`*.sqlite3` files) directly in the store directory
/// `store_dir`, sorted. A directory that cannot be read holds none.
pub(crate) fn realm_databases_in(store_dir: &Path) -> Vec<PathBuf> {
    let mut databases: Vec<PathBuf> = std::fs::read_dir(store_dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("sqlite3")
        })
        .collect();
    databases.sort();
    databases
}

/// Report-shaping options for the read-only diagnosis. Options change what
/// is *reported*, never what is read — every mode honors the module safety
/// contract.
#[derive(Debug, Clone, Copy, Default)]
pub struct DoctorOptions {
    /// Emit one [`FINDING_STORAGE_COMPAT_SESSION`] finding per censused
    /// session in addition to the per-store session-format census.
    pub verbose: bool,
}

/// The mob stores a diagnosis leaves out: what a caller that may not
/// address every mob of a host is not answered. A store that is left out is
/// not swept: it has no inventory row and no finding, and the three
/// censuses over mob stores do not count it.
///
/// A mob's store is named by the name of its file under `mobs/`, and its
/// agent memory by the name of its directory under a memory root's
/// [`HOSTED_MOBS_DIR`]: the names a gateway gives them. Whoever hands a
/// diagnosis this value knows which mobs these are; the diagnosis reads no
/// record to decide it. The state directory's own mob store, the realm's
/// two databases under `mobs/` and a memory root's own realm files are
/// never left out.
///
/// The value names what is shown ([`Self::showing_only`]): the stores and
/// the memory directories of the mobs its caller is answered. Every other
/// store of one mob under `mobs/` and every other memory directory of a
/// hosted mob is left out, with what lies beside or in it: so is a store or
/// a directory of an id under which no mob stands. Beside a store that is
/// shown its two lock files are shown, and beside a store or a memory
/// database that is shown a backup or a quarantined copy only when it is
/// not older than the mob ([`shown_by_its_time`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MobStoresLeftOut {
    /// What is shown of the mobs' stores and memory, when not all of it
    /// is. `None`: no store is left out.
    shown: Option<MobStoresShown>,
}

/// The stores and the memory directories a diagnosis shows when it leaves
/// the others out, each with the time its mob was created at (milliseconds
/// of the host's clock; `None` where that did not read).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct MobStoresShown {
    /// By the name of the store's file under `mobs/`.
    stores: BTreeMap<OsString, Option<u64>>,
    /// By the name of the mob's directory under [`HOSTED_MOBS_DIR`].
    memory_dirs: BTreeMap<OsString, Option<u64>>,
}

impl MobStoresLeftOut {
    /// No store is left out: the whole diagnosis.
    pub(crate) fn none() -> Self {
        Self::default()
    }

    /// Every store of one mob under `mobs/` and every memory directory of a
    /// hosted mob is left out.
    pub(crate) fn every() -> Self {
        Self {
            shown: Some(MobStoresShown::default()),
        }
    }

    /// Every store of one mob under `mobs/` and every memory directory of a
    /// hosted mob is left out but those named: `stores` by the names of
    /// their files and `memory_dirs` by the names of their directories,
    /// each with the time its mob was created at (milliseconds of the
    /// host's clock; `None` where it did not read).
    pub(crate) fn showing_only(
        stores: impl IntoIterator<Item = (OsString, Option<u64>)>,
        memory_dirs: impl IntoIterator<Item = (OsString, Option<u64>)>,
    ) -> Self {
        Self {
            shown: Some(MobStoresShown {
                stores: stores.into_iter().collect(),
                memory_dirs: memory_dirs.into_iter().collect(),
            }),
        }
    }

    /// Whether the database `database` of the child root is left out: the
    /// store of one mob (not one of the realm's two databases) that this
    /// value does not show.
    fn store(&self, database: &Path) -> bool {
        crate::child_mob_storage::ChildMobDatabase::classify(database)
            == crate::child_mob_storage::ChildMobDatabase::MobEventLog
            && self.shown.as_ref().is_some_and(|shown| {
                !database
                    .file_name()
                    .is_some_and(|name| shown.stores.contains_key(name))
            })
    }

    /// Whether the memory directory `dir` of a hosted mob is left out: one
    /// this value does not show.
    fn memory_dir(&self, dir: &Path) -> bool {
        self.shown.as_ref().is_some_and(|shown| {
            !dir.file_name()
                .is_some_and(|name| shown.memory_dirs.contains_key(name))
        })
    }

    /// Whether the file `artifact` of the child root is left out. Where
    /// stores are left out, every file is but those of the realm's two
    /// databases and those beside a store that is shown: a file whose name
    /// is that store's name followed by `.` and more. Beside such a store
    /// its two lock files are shown (their names hold no time, and the
    /// store of the mob keeps those very files), and a backup or a
    /// quarantined copy by the time in its name ([`shown_by_its_time`]);
    /// any other file beside it is left out.
    fn artifact_of_a_store(&self, artifact: &Path) -> bool {
        let Some(shown) = &self.shown else {
            return false;
        };
        let Some(name) = artifact.file_name().and_then(|name| name.to_str()) else {
            return true;
        };
        let is_of = |database: &str| {
            name.strip_prefix(database)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        let custody =
            meerkat_mob_mcp::MobMcpState::persistent_forked_participant_store_path(Path::new(""));
        if is_of(crate::child_mob_storage::REALM_PROFILE_DATABASE)
            || custody
                .file_name()
                .and_then(|custody| custody.to_str())
                .is_some_and(is_of)
        {
            return false;
        }
        let beside_a_shown_store = shown.stores.iter().find_map(|(store, created_at_ms)| {
            let rest = name.strip_prefix(store.to_str()?)?;
            (rest.is_empty() || rest.starts_with('.')).then_some((rest, *created_at_ms))
        });
        match beside_a_shown_store {
            Some((rest, created_at_ms)) => {
                !(matches!(rest, "" | ".mfence" | ".mpresence")
                    || shown_by_its_time(name, created_at_ms))
            }
            None => true,
        }
    }

    /// Whether the file `artifact` of the hosted mob's memory directory
    /// `dir` is left out: where stores are left out, a backup or a
    /// quarantined copy that is not shown by the time in its name
    /// ([`shown_by_its_time`]) against the mob of the directory. Every
    /// other file of a directory that is shown is shown; a directory that
    /// is left out is not swept at all.
    fn artifact_of_a_memory_dir(&self, dir: &Path, artifact: &Path) -> bool {
        let Some(shown) = &self.shown else {
            return false;
        };
        let Some(created_at_ms) = dir.file_name().and_then(|name| shown.memory_dirs.get(name))
        else {
            return true;
        };
        let Some(name) = artifact.file_name().and_then(|name| name.to_str()) else {
            return true;
        };
        let timed = crate::storage_migrate::is_registered_backup_artifact_name(name)
            || crate::storage_migrate::is_registered_quarantine_artifact_name(name);
        timed && !shown_by_its_time(name, *created_at_ms)
    }
}

/// Whether the backup or quarantined copy named `name` is shown with what a
/// mob created at `created_at_ms` keeps (milliseconds of the host's clock;
/// `None` where that did not read): when the time its name holds
/// ([`crate::storage_migrate::registered_artifact_time_secs`], in seconds)
/// is not before the mob's creation, so a file older than that mob is not.
/// A file whose age cannot be told is not shown: one whose name holds no
/// such time, and every backup and quarantined copy where the mob's
/// creation did not read.
///
/// Both times are readings of a wall clock: the name's by the process that
/// wrote the file, the mob's by the host that created the mob.
fn shown_by_its_time(name: &str, created_at_ms: Option<u64>) -> bool {
    match (
        crate::storage_migrate::registered_artifact_time_secs(name),
        created_at_ms,
    ) {
        (Some(written_at_secs), Some(created_at_ms)) => {
            written_at_secs.saturating_mul(1000) >= created_at_ms
        }
        _ => false,
    }
}

/// The directories of the memory root `root` a diagnosis sweeps
/// ([`memory_store_dirs`]): the root itself, and the directory of each
/// hosted mob that `left_out` does not leave out.
fn memory_store_dirs_swept(root: &Path, left_out: &MobStoresLeftOut) -> Vec<PathBuf> {
    memory_store_dirs(root)
        .into_iter()
        .filter(|dir| dir.as_path() == root || !left_out.memory_dir(dir))
        .collect()
}

/// Read-only diagnosis of Meta state directories, cold (no live runtime;
/// the durability-resolution census reports
/// [`FINDING_DURABILITY_CENSUS_UNAVAILABLE`]). See the module docs for the
/// safety contract.
pub async fn diagnose_state_dir(scope: &DiagnoseScope) -> StorageDiagnosis {
    diagnose_state_dir_with_runtime(scope, None).await
}

/// Read-only diagnosis with the live runtime's composition-time storage
/// resolution attached as findings (H1/H2 durability census). Gateway RPC
/// surfaces pass [`crate::unified_runtime::UnifiedRuntime::resolved_storage`].
pub async fn diagnose_state_dir_with_runtime(
    scope: &DiagnoseScope,
    resolved: Option<ResolvedStorageSummary>,
) -> StorageDiagnosis {
    diagnose_state_dir_with_options(scope, resolved, DoctorOptions::default()).await
}

/// [`diagnose_state_dir_with_runtime`] with explicit report-shaping options
/// (the verbose form of the session-format census).
pub async fn diagnose_state_dir_with_options(
    scope: &DiagnoseScope,
    resolved: Option<ResolvedStorageSummary>,
    options: DoctorOptions,
) -> StorageDiagnosis {
    diagnose_state_dir_leaving_out(scope, resolved, options, MobStoresLeftOut::none()).await
}

/// [`diagnose_state_dir_with_options`] without the mob stores `left_out`
/// names: the diagnosis a door hands a caller that may not address every
/// mob of its host. Every other caller of the doctor reads the whole
/// directory.
pub(crate) async fn diagnose_state_dir_leaving_out(
    scope: &DiagnoseScope,
    resolved: Option<ResolvedStorageSummary>,
    options: DoctorOptions,
    left_out: MobStoresLeftOut,
) -> StorageDiagnosis {
    let scope = scope.clone();
    match tokio::task::spawn_blocking(move || {
        diagnose_blocking_leaving_out(&scope, resolved, options, &left_out)
    })
    .await
    {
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

/// Blocking diagnosis, for callers without an async context (the module-only
/// RPC path is synchronous).
pub fn diagnose_state_dir_blocking(
    scope: &DiagnoseScope,
    resolved: Option<ResolvedStorageSummary>,
) -> StorageDiagnosis {
    diagnose_state_dir_blocking_with_options(scope, resolved, DoctorOptions::default())
}

/// [`diagnose_state_dir_blocking`] with explicit report-shaping options.
pub fn diagnose_state_dir_blocking_with_options(
    scope: &DiagnoseScope,
    resolved: Option<ResolvedStorageSummary>,
    options: DoctorOptions,
) -> StorageDiagnosis {
    diagnose_blocking_leaving_out(scope, resolved, options, &MobStoresLeftOut::none())
}

/// The blocking diagnosis without the mob stores `left_out` names
/// ([`diagnose_state_dir_leaving_out`]).
fn diagnose_blocking_leaving_out(
    scope: &DiagnoseScope,
    resolved: Option<ResolvedStorageSummary>,
    options: DoctorOptions,
    left_out: &MobStoresLeftOut,
) -> StorageDiagnosis {
    let mut diagnosis = StorageDiagnosis::default();

    // Dedup candidate roots by canonical identity while preserving order, so
    // two spellings of one directory do not double-report twins.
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

    for root in &roots {
        sweep_state_dir(
            root,
            scope.realm.as_deref(),
            options,
            left_out,
            &mut diagnosis,
        );
    }

    // Retained-recovery-state coverage statement: nothing meta persists
    // marks a session as held-for-recovery or quarantined — those verdicts
    // (SESSION_DURABLE_TAIL_HELD_FOR_RECOVERY /
    // SESSION_DURABLE_EVIDENCE_QUARANTINED) are derived at load time by the
    // meerkat runtime from runtime-store vs session-store evidence. Probing
    // them would mean loading through the validating restore path this
    // doctor deliberately avoids, so the limit is stated instead of papered
    // over with a fabricated census.
    diagnosis.findings.push(StorageFinding::new(
        FindingSeverity::Info,
        FINDING_RECOVERY_HOLD_CENSUS,
        "retained-recovery-state census: meta stores persist no held-for-recovery or \
         quarantine markers; durable-tail holds and evidence quarantine are load-time verdicts \
         of the meerkat runtime (SESSION_DURABLE_TAIL_HELD_FOR_RECOVERY / \
         SESSION_DURABLE_EVIDENCE_QUARANTINED) and surface in this report only through session \
         load/decode findings",
    ));

    match resolved {
        Some(summary) => attach_live_durability(&mut diagnosis, summary),
        None => diagnosis.findings.push(StorageFinding::new(
            FindingSeverity::Info,
            FINDING_DURABILITY_CENSUS_UNAVAILABLE,
            "durability-resolution census unavailable: cold-directory diagnosis cannot see \
             composition-time resolution; invoke through a live gateway for the H1/H2 census",
        )),
    }

    diagnosis
}

/// The Meta implementation of the [`StorageMigrator`] diagnose seam.
///
/// Deliberately a dumb unit struct delegating to [`diagnose_state_dir`], the
/// same shape as `meerkat_store::doctor::DiskStorageMigrator`.
///
/// The M6 mutation verbs ([`Self::migrate`], [`Self::prune`]) are **inherent
/// methods on this concrete type**, not additions to the meerkat-owned
/// [`StorageMigrator`] trait and not a meta-side extension trait: the core
/// trait stays diagnose-only (meerkat owns its contract), and an extension
/// trait would be uncallable through the `&dyn StorageMigrator` that
/// [`crate::storage_provider::MetaStorageProvider::migrator`] returns
/// anyway. Callers that want mutation hold the concrete migrator — it is a
/// `Copy` unit struct, so "obtaining" one is `MetaStorageMigrator` — and
/// the `meta_gateway storage-migrate` / `storage-prune` verbs are thin
/// wrappers over the same [`crate::storage_migrate`] library functions.
#[derive(Debug, Clone, Copy, Default)]
pub struct MetaStorageMigrator;

impl MetaStorageMigrator {
    /// The fenced M6 migration pass over one Meta state directory
    /// (blocking; see [`crate::storage_migrate::migrate_state_dir`]). Async
    /// callers should wrap it in `spawn_blocking`.
    pub fn migrate(
        &self,
        state_dir: &std::path::Path,
        mode: crate::storage_migrate::MigrateMode,
        adopt: Option<&std::path::Path>,
    ) -> crate::storage_migrate::MetaMigrateReport {
        crate::storage_migrate::migrate_state_dir(state_dir, mode, adopt)
    }

    /// Registered maintenance-artifact lifecycle over one Meta state
    /// directory (blocking; see [`crate::storage_migrate::prune_state_dir`]).
    pub fn prune(
        &self,
        state_dir: &std::path::Path,
        older_than_days: u64,
        mode: crate::storage_migrate::MigrateMode,
    ) -> crate::storage_migrate::MetaPruneReport {
        crate::storage_migrate::prune_state_dir(state_dir, older_than_days, mode)
    }
}

#[async_trait]
impl StorageMigrator for MetaStorageMigrator {
    async fn diagnose(
        &self,
        scope: &DiagnoseScope,
    ) -> Result<StorageDiagnosis, StorageDiagnosticsError> {
        Ok(diagnose_state_dir(scope).await)
    }
}

fn attach_live_durability(diagnosis: &mut StorageDiagnosis, summary: ResolvedStorageSummary) {
    diagnosis.findings.push(StorageFinding::new(
        FindingSeverity::Info,
        FINDING_BLOB_DURABILITY,
        format!(
            "blob slot resolved to '{}' (persistent: {})",
            summary.blob_durability.as_str(),
            summary.blob_durability.is_persistent()
        ),
    ));
    let message = match summary.session_store_incremental {
        Some(true) => "session store advertises incremental persistence".to_string(),
        Some(false) => "session store lacks incremental persistence; session persistence \
                        degrades to whole-blob saves on every turn"
            .to_string(),
        None => "no persistent session service (ephemeral session lifecycle)".to_string(),
    };
    diagnosis.findings.push(StorageFinding::new(
        FindingSeverity::Info,
        FINDING_SESSION_STORE_INCREMENTAL,
        message,
    ));
}

/// The Console's session fence record in `state_dir`, read without creating
/// or changing anything: one finding per principal whose token has no `exp`
/// (the principal and the flag only), or one for a record that cannot be
/// read.
fn report_console_session_record(state_dir: &Path, out: &mut StorageDiagnosis) {
    let path = state_dir.join(crate::auth::session_fence::CONSOLE_SESSION_FENCES_FILE);
    match crate::auth::session_fence::read_console_session_record(&path) {
        Ok(None) => {}
        Ok(Some(summary)) => {
            for principal in summary.non_expiring_principals {
                out.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Warning,
                        FINDING_CONSOLE_NON_EXPIRING_PRINCIPAL,
                        format!(
                            "console principal {principal} signed in with a token that has no \
                             exp (non-expiring); only a session revocation ends it"
                        ),
                    )
                    .with_path(path.clone()),
                );
            }
        }
        Err(error) => out.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_CONSOLE_SESSION_RECORD_UNREADABLE,
                error.to_string(),
            )
            .with_path(path),
        ),
    }
}

fn sweep_state_dir(
    state_dir: &Path,
    identity_filter: Option<&str>,
    options: DoctorOptions,
    left_out: &MobStoresLeftOut,
    out: &mut StorageDiagnosis,
) {
    if !state_dir.is_dir() {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_STATE_ROOT_MISSING,
                "scoped state directory does not exist",
            )
            .with_path(state_dir.to_path_buf()),
        );
        return;
    }

    report_console_session_record(state_dir, out);

    let label = state_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| state_dir.display().to_string());
    let mut entry = StorageInventoryEntry::new(label, state_dir.to_path_buf());

    // Top-level database census: inventory, empty shells, twins, ledger
    // state per family.
    for family in DATABASE_FAMILIES {
        let present: Vec<PathBuf> = family
            .spellings
            .iter()
            .map(|spelling| state_dir.join(spelling))
            .filter(|path| path.is_file())
            .collect();
        if family.name == "sessions" {
            // A sessions spelling holding the session-store retired stamp is
            // the tripwire `storage-migrate --session-db` leaves at a moved
            // file's old path, not a second copy.
            let copies: Vec<PathBuf> = present
                .iter()
                .filter(|path| !crate::storage_migrate::is_session_store_tripwire(path))
                .cloned()
                .collect();
            report_twins(family.name, &copies, out);
        } else {
            report_twins(family.name, &present, out);
        }
        for db_path in &present {
            entry
                .databases
                .push(inspect_database(db_path, family.ledger_domains, out));
        }
        if family.name == "sessions" {
            for db_path in &present {
                census_session_format(db_path, CompatStore::Sessions, None, options, out);
            }
        }
        if family.name == "runtime" {
            for db_path in &present {
                census_session_format(db_path, CompatStore::Runtime, None, options, out);
            }
        }
        if family.name == "continuity" {
            for db_path in &present {
                census_continuity_snapshots(db_path, identity_filter, out);
                census_session_format(
                    db_path,
                    CompatStore::Continuity,
                    identity_filter,
                    options,
                    out,
                );
            }
        }
        if family.name == "console" {
            for db_path in &present {
                sweep_console_blob_references(db_path, state_dir, out);
            }
        }
        if family.name == "workgraph-admission" && !present.is_empty() {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_WORKGRAPH_ADMISSION_SIDECAR,
                    "workgraph admission sidecar lock database (cross-process admission lock; \
                     the file persists after normal use — a held RESERVED lock means a live \
                     process is mid-admission)",
                )
                .with_path(present[0].clone()),
            );
        }
    }

    // The canonical jobs database is inherited from the Meerkat-level realm
    // bundle, so it lives under `<state>/<realm>/jobs.sqlite3` rather than in
    // Meta's top-level database family. The census inspects every realm an
    // installation can carry (the fresh default and an adopted predecessor
    // realm) through that composed path and its own schema-domain ledger.
    for jobs_path in crate::storage_predecessor::realm_jobs_databases(state_dir) {
        entry
            .databases
            .push(inspect_database(&jobs_path, &["jobs"], out));
    }

    // Durable child mobs live in Meerkat's child root under the state dir:
    // per-mob event logs plus realm-scoped profile and custody databases,
    // all on Meerkat's `mob` schema domain. A mob's store that is left out
    // is not inspected.
    for db_path in crate::child_mob_storage::child_mob_databases(state_dir)
        .into_iter()
        .filter(|database| !left_out.store(database))
    {
        entry
            .databases
            .push(inspect_database(&db_path, &["mob"], out));
    }

    // Agent-memory realm roots: twin census across the two spellings, then
    // per-realm database inventory inside each existing root.
    let memory_roots: Vec<PathBuf> = MEMORY_ROOT_SPELLINGS
        .iter()
        .map(|spelling| state_dir.join(spelling))
        .filter(|path| path.is_dir())
        .collect();
    report_twins("agent-memory", &memory_roots, out);
    for memory_root in &memory_roots {
        sweep_memory_root(memory_root, left_out, &mut entry, out);
    }

    sweep_blob_root(state_dir, out);

    sweep_first_boot_manifest(state_dir, out);

    census_rollback(state_dir, left_out, out);

    // Gateway-home artifacts, reported when materialized inside a scoped
    // root (the meta_gateway XDG home is itself a valid root to pass).
    let peer_key = state_dir.join(GATEWAY_PEER_KEY_FILE);
    if peer_key.is_file() {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_PEER_KEY_FILE,
                "gateway peer signing key",
            )
            .with_path(peer_key),
        );
    }
    let registry = state_dir.join(RUNTIME_REGISTRY_FILE);
    if registry.is_file() {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_RUNTIME_REGISTRY,
                "gateway runtime registry",
            )
            .with_path(registry),
        );
    }

    // Filesystem artifacts beside the databases (state root plus the memory
    // realm roots, each with the stores of the mobs hosted below it). What
    // lies beside a store or in a memory directory that is left out is
    // left out with it, and beside one that is shown a backup or a
    // quarantined copy is shown by the time in its name. The prune verb's
    // listing of this state directory holds the root and the memory roots,
    // and not the child root.
    sweep_artifacts(state_dir, Some(state_dir), |_| false, out);
    for memory_root in &memory_roots {
        for dir in memory_store_dirs_swept(memory_root, left_out) {
            if dir.as_path() == memory_root.as_path() {
                sweep_artifacts(&dir, Some(state_dir), |_| false, out);
            } else {
                sweep_artifacts(
                    &dir,
                    Some(state_dir),
                    |file| left_out.artifact_of_a_memory_dir(&dir, file),
                    out,
                );
            }
        }
    }
    let child_mob_root = crate::child_mob_storage::child_mob_root(state_dir);
    if child_mob_root.is_dir() {
        sweep_artifacts(
            &child_mob_root,
            None,
            |file| left_out.artifact_of_a_store(file),
            out,
        );
    }

    out.inventory.push(entry);
}

/// Two or more spellings of one database family in the same directory is the
/// split-brain twin finding: every surface keeps writing its own spelling and
/// the histories silently diverge.
fn report_twins(family: &str, present: &[PathBuf], out: &mut StorageDiagnosis) {
    if present.len() < 2 {
        return;
    }
    let paths = present
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(" and ");
    out.findings.push(
        StorageFinding::new(
            FindingSeverity::Error,
            FINDING_FILE_NAME_TWINS,
            format!(
                "{} spellings of the '{family}' store exist side by side: {paths}; surfaces \
                 disagree on which file is authoritative — reconcile before writing through \
                 either copy (migration lands in Phase M6)",
                present.len()
            ),
        )
        .with_path(present[0].clone()),
    );
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, rusqlite::Error> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn user_table_count(conn: &Connection) -> Result<i64, rusqlite::Error> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
        [],
        |row| row.get(0),
    )
}

/// Inventory one database file: empty-shell probe plus schema-ledger state
/// for the expected domains (and any unexpected ledger rows).
fn inspect_database(
    db_path: &Path,
    expected_domains: &[&str],
    out: &mut StorageDiagnosis,
) -> DatabaseInventory {
    let mut inventory = DatabaseInventory::new(db_path.to_path_buf());
    let conn = match meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly) {
        Ok(conn) => conn,
        Err(err) => {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_DATABASE_UNREADABLE,
                    format!("cannot open database read-only: {err}"),
                )
                .with_path(db_path.to_path_buf()),
            );
            return inventory;
        }
    };

    match user_table_count(&conn) {
        Ok(0) => {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_EMPTY_DATABASE_SHELL,
                    "database file exists but contains no tables (empty shell)",
                )
                .with_path(db_path.to_path_buf()),
            );
        }
        Ok(_) => {}
        Err(err) => {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_DATABASE_UNREADABLE,
                    format!("cannot read sqlite_master: {err}"),
                )
                .with_path(db_path.to_path_buf()),
            );
            return inventory;
        }
    }

    let ledger_present = match table_exists(&conn, "meerkat_schema") {
        Ok(present) => present,
        Err(err) => {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_DATABASE_UNREADABLE,
                    format!("cannot read schema ledger: {err}"),
                )
                .with_path(db_path.to_path_buf()),
            );
            return inventory;
        }
    };

    if !ledger_present {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_NO_SCHEMA_LEDGER,
                "existing database has no meerkat_schema ledger (written before the M3 \
                 shared-mechanics port; expected — the owning store baselines it on next \
                 write open)",
            )
            .with_path(db_path.to_path_buf()),
        );
        for expected in expected_domains {
            inventory.domains.push(((*expected).to_string(), None));
        }
        return inventory;
    }

    for expected in expected_domains {
        match meerkat_sqlite::domain_version(&conn, expected) {
            Ok(version) => inventory.domains.push(((*expected).to_string(), version)),
            Err(err) => out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_DATABASE_UNREADABLE,
                    format!("cannot read ledger version for domain '{expected}': {err}"),
                )
                .with_path(db_path.to_path_buf()),
            ),
        }
    }
    // Surface ledger rows for domains this census did not expect on the file
    // (versions reported without judgment; supported-version authority lives
    // with the owning stores).
    let extra_rows = (|| -> Result<Vec<(String, i64)>, rusqlite::Error> {
        let mut statement =
            conn.prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })();
    match extra_rows {
        Ok(rows) => {
            for (domain, version) in rows {
                if !inventory.domains.iter().any(|(name, _)| *name == domain) {
                    inventory.domains.push((domain, Some(version)));
                }
            }
        }
        Err(err) => out.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DATABASE_UNREADABLE,
                format!("cannot enumerate schema ledger rows: {err}"),
            )
            .with_path(db_path.to_path_buf()),
        ),
    }
    inventory
}

/// Document-format census over a continuity store: raw read-only SQL over
/// `session_snapshots.data`, each payload classified as a current 0.8.11
/// document, a released 0.8.10 envelope (interpretable only through the
/// explicit one-time importer), or undecodable. The 0.8.11 reset deleted the
/// embedded checkpoint verification lattice, so there is no stamp census any
/// more — envelope vintage and decodability are the remaining real facts.
fn census_continuity_snapshots(
    db_path: &Path,
    identity_filter: Option<&str>,
    out: &mut StorageDiagnosis,
) {
    let Ok(conn) = meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
    else {
        return; // already reported by inspect_database
    };
    match table_exists(&conn, "session_snapshots") {
        Ok(true) => {}
        Ok(false) => return,
        Err(_) => return, // already reported by inspect_database
    }

    // identity -> (current-format, released-0.8.10)
    let mut census: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut undecodable = 0usize;
    // (session id, identity, error) per head-canonical session whose head or
    // strand rows fail to materialize into the document restore would load.
    let mut materialization_failures: Vec<(String, String, String)> = Vec::new();
    // Sessions whose blob row is shadowed by a head-canonical head row.
    let mut archived: BTreeMap<String, usize> = BTreeMap::new();

    // The head-canonical channel (M4b) may not exist in this file: a state
    // directory only carries it once a delta write committed the ledger bump.
    let head_canonical = table_exists(&conn, "continuity_session_heads").unwrap_or(false);

    let result = (|| -> Result<(), rusqlite::Error> {
        let mut statement =
            conn.prepare("SELECT session_id, identity, data FROM session_snapshots")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let identity: String = row.get(1)?;
            if identity_filter.is_some_and(|filter| filter != identity) {
                continue;
            }
            // Canonical-representation rule: a head row means this blob is a
            // frozen archive that is never read or written again. Classifying
            // it would census a document nothing serves.
            if head_canonical && session_is_head_canonical(&conn, &session_id)? {
                *archived.entry(identity).or_default() += 1;
                continue;
            }
            let data: Vec<u8> = row.get(2)?;
            if serde_json::from_slice::<Session>(&data).is_ok() {
                census.entry(identity).or_default().0 += 1;
            } else if meerkat_core::import_released_0810_session(&data).is_ok() {
                // Read-only classification: the import receipt is discarded,
                // nothing is adopted or rewritten here.
                census.entry(identity).or_default().1 += 1;
            } else {
                undecodable += 1;
            }
        }
        Ok(())
    })();

    if head_canonical && result.is_ok() {
        census_head_canonical_sessions(
            &conn,
            identity_filter,
            &mut census,
            &mut undecodable,
            &mut materialization_failures,
        );
    }

    if let Err(err) = result {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DATABASE_UNREADABLE,
                format!("continuity snapshot census query failed: {err}"),
            )
            .with_path(db_path.to_path_buf()),
        );
        return;
    }

    for (identity, (current, released)) in &census {
        if *released > 0 {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Warning,
                    FINDING_RELEASED_0810_CONTINUITY_SNAPSHOTS,
                    format!(
                        "{released} released-0.8.10 session document(s) ({current} current) for \
                         identity '{identity}'; interpretable only through the one-time 0.8.11 \
                         import"
                    ),
                )
                .with_path(db_path.to_path_buf())
                .with_realm(identity.clone()),
            );
        }
    }
    for (session_id, identity, error) in &materialization_failures {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_CONTINUITY_HEAD_MATERIALIZATION_FAILED,
                format!(
                    "head-canonical session '{session_id}' fails to materialize ({error}); \
                     restore will reject it"
                ),
            )
            .with_path(db_path.to_path_buf())
            .with_realm(identity.clone()),
        );
    }
    if undecodable > 0 {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Warning,
                FINDING_CONTINUITY_SNAPSHOT_UNDECODABLE,
                format!("{undecodable} snapshot payload(s) did not decode as a session document"),
            )
            .with_path(db_path.to_path_buf()),
        );
    }
    for (identity, count) in &archived {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_CONTINUITY_ARCHIVED_SNAPSHOT,
                format!(
                    "{count} frozen session-snapshot archive(s) for identity '{identity}' are \
                     shadowed by head-canonical rows and are never read or written again — \
                     reclaimable dead weight (no automated archive-prune verb ships yet)"
                ),
            )
            .with_path(db_path.to_path_buf())
            .with_realm(identity.clone()),
        );
    }
}

fn session_is_head_canonical(conn: &Connection, session_id: &str) -> Result<bool, rusqlite::Error> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM continuity_session_heads WHERE session_id = ?1)",
        [session_id],
        |row| row.get::<_, bool>(0),
    )
}

/// Census the head-canonical half of the file: each `continuity_session_heads`
/// row is classified by envelope vintage from its raw metadata (a released
/// 0.8.10 stamp key marks it importer-only), and current heads pay the full
/// materialization the blob path pays — decoding the head-covered strand rows
/// into the document restore will actually load.
fn census_head_canonical_sessions(
    conn: &Connection,
    identity_filter: Option<&str>,
    census: &mut BTreeMap<String, (usize, usize)>,
    undecodable: &mut usize,
    materialization_failures: &mut Vec<(String, String, String)>,
) {
    let mut statement = match conn
        .prepare("SELECT session_id, identity, head_json FROM continuity_session_heads")
    {
        Ok(statement) => statement,
        Err(_) => return,
    };
    let Ok(mut rows) = statement.query([]) else {
        return;
    };
    while let Ok(Some(row)) = rows.next() {
        let (Ok(session_id), Ok(identity), Ok(head_json)) = (
            row.get::<_, String>(0),
            row.get::<_, String>(1),
            row.get::<_, Vec<u8>>(2),
        ) else {
            *undecodable += 1;
            continue;
        };
        if identity_filter.is_some_and(|filter| filter != identity) {
            continue;
        }
        let Ok(head_value) = serde_json::from_slice::<serde_json::Value>(&head_json) else {
            *undecodable += 1;
            continue;
        };
        if head_value
            .get("metadata")
            .and_then(|metadata| metadata.get(RELEASED_CHECKPOINT_STAMP_KEY))
            .is_some()
        {
            census.entry(identity).or_default().1 += 1;
            continue;
        }
        let Ok(head) =
            serde_json::from_slice::<meerkat_core::session_store::SessionHead>(&head_json)
        else {
            *undecodable += 1;
            continue;
        };
        match materialize_head_canonical_session(conn, &head) {
            Ok(_) => {
                census.entry(identity).or_default().0 += 1;
            }
            Err(error) => {
                materialization_failures.push((session_id, identity, error));
            }
        }
    }
}

fn materialize_head_canonical_session(
    conn: &Connection,
    head: &meerkat_core::session_store::SessionHead,
) -> Result<Session, String> {
    let mut statement = conn
        .prepare(
            "SELECT message_json FROM continuity_strand_messages
             WHERE session_id = ?1 AND strand = ?2 AND seq < ?3 ORDER BY seq ASC",
        )
        .map_err(|error| error.to_string())?;
    let count = i64::try_from(head.message_count).unwrap_or(i64::MAX);
    let rows = statement
        .query_map(
            rusqlite::params![head.id.to_string(), head.strand.as_str(), count],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let messages = rows
        .iter()
        .map(|bytes| serde_json::from_slice::<meerkat_core::types::Message>(bytes))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("strand row does not decode: {error}"))?;
    let loaded = messages.len();
    head.clone().into_session(messages).map_err(|error| {
        format!(
            "{error} (strand '{}' served {loaded} row(s), head expects {}, rewrite_count {}, \
             row prefix {}, lineage anchor {})",
            head.strand,
            head.message_count,
            head.rewrite_count,
            if head.message_row_prefix.is_some() {
                "present"
            } else {
                "absent"
            },
            if head.row_lineage_anchor.is_some() {
                "present"
            } else {
                "absent"
            },
        )
    })
}

/// Which session-bearing store a compatibility census sweeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompatStore {
    /// The meerkat session store (`sessions` + `session_heads` tables).
    Sessions,
    /// The continuity store (`session_snapshots` + `continuity_session_heads`).
    Continuity,
    /// The meerkat runtime store (`runtime_session_snapshots` table).
    Runtime,
}

impl CompatStore {
    fn label(self) -> &'static str {
        match self {
            Self::Sessions => "sessions",
            Self::Continuity => "continuity",
            Self::Runtime => "runtime",
        }
    }
}

/// Which persisted representation is authoritative for a censused session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepresentationAuthority {
    /// A whole-document blob row with no head row shadowing it.
    WholeBlob,
    /// A head row (+ out-of-line rows); any blob row is a frozen archive.
    HeadCanonical,
}

impl RepresentationAuthority {
    fn as_str(self) -> &'static str {
        match self {
            Self::WholeBlob => "whole-blob",
            Self::HeadCanonical => "head-canonical",
        }
    }
}

/// Checkpoint-stamp schema evidence, from the minimal
/// `metadata[RELEASED_CHECKPOINT_STAMP_KEY].schema_version` parse — no
/// verification pass.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StampSchemaEvidence {
    /// No checkpoint stamp in the metadata (legacy unstamped document).
    Absent,
    Version(u64),
    /// Present but not minimally parseable (never laundered into a version).
    Malformed(String),
}

impl StampSchemaEvidence {
    fn census_key(&self) -> String {
        match self {
            Self::Absent => "unstamped".to_string(),
            Self::Version(version) => version.to_string(),
            Self::Malformed(_) => MALFORMED_CENSUS_KEY.to_string(),
        }
    }

    fn display(&self) -> String {
        match self {
            Self::Absent => "unstamped".to_string(),
            Self::Version(version) => version.to_string(),
            Self::Malformed(error) => format!("malformed ({error})"),
        }
    }
}

/// Transcript-history witness format evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WitnessFormatEvidence {
    Format(u64),
    Malformed(String),
}

impl WitnessFormatEvidence {
    fn census_key(&self) -> String {
        match self {
            Self::Format(format) => format.to_string(),
            Self::Malformed(_) => MALFORMED_CENSUS_KEY.to_string(),
        }
    }

    fn display(&self) -> String {
        match self {
            Self::Format(format) => format.to_string(),
            Self::Malformed(error) => format!("malformed ({error})"),
        }
    }
}

/// `metadata[RELEASED_CHECKPOINT_STAMP_KEY].schema_version`, minimally.
fn classify_stamp_schema(
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> StampSchemaEvidence {
    let Some(stamp) = metadata.get(RELEASED_CHECKPOINT_STAMP_KEY) else {
        return StampSchemaEvidence::Absent;
    };
    let Some(fields) = stamp.as_object() else {
        return StampSchemaEvidence::Malformed("checkpoint stamp is not a JSON object".to_string());
    };
    match fields
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(version) => StampSchemaEvidence::Version(version),
        None => StampSchemaEvidence::Malformed(
            "checkpoint stamp carries no numeric schema_version".to_string(),
        ),
    }
}

/// The witness format the document's evidence names: a bare-string carrier
/// is format 2, an object carrier declares its own `witness_format`, and a
/// document with no carrier is implied by its stamp schema (schema >=
/// [`WITNESS_V3_MIN_STAMP_SCHEMA`] was minted over the v3 witness,
/// everything else over v2).
fn classify_witness_format(
    metadata: &serde_json::Map<String, serde_json::Value>,
    stamp: &StampSchemaEvidence,
) -> WitnessFormatEvidence {
    match metadata.get(RELEASED_TRANSCRIPT_HISTORY_WITNESS_KEY) {
        Some(serde_json::Value::String(_)) => WitnessFormatEvidence::Format(2),
        Some(serde_json::Value::Object(fields)) => match fields
            .get("witness_format")
            .and_then(serde_json::Value::as_u64)
        {
            Some(format) => WitnessFormatEvidence::Format(format),
            None => WitnessFormatEvidence::Malformed(
                "witness carrier object carries no numeric witness_format".to_string(),
            ),
        },
        Some(_) => WitnessFormatEvidence::Malformed(
            "witness carrier is neither a digest string nor an object".to_string(),
        ),
        None => match stamp {
            StampSchemaEvidence::Version(version) if *version >= WITNESS_V3_MIN_STAMP_SCHEMA => {
                WitnessFormatEvidence::Format(3)
            }
            _ => WitnessFormatEvidence::Format(2),
        },
    }
}

/// One censused session's verbose row.
struct CompatSessionRow {
    session_id: String,
    identity: Option<String>,
    representation: RepresentationAuthority,
    stamp: StampSchemaEvidence,
    witness: WitnessFormatEvidence,
}

/// Accumulator for one database's session-format census.
#[derive(Default)]
struct CompatCensus {
    verbose: bool,
    total: usize,
    head_canonical: usize,
    whole_blob: usize,
    /// census key (`"unstamped"`, `"<n>"`, `"malformed"`) → count.
    stamp_schemas: BTreeMap<String, usize>,
    witness_formats: BTreeMap<String, usize>,
    /// Individually reported unreadable rows (session id, identity, error),
    /// capped at [`COMPAT_UNREADABLE_REPORT_CAP`].
    unreadable: Vec<(String, Option<String>, String)>,
    unreadable_overflow: usize,
    /// Per-session verbose rows (collected only when `verbose`).
    rows: Vec<CompatSessionRow>,
}

impl CompatCensus {
    fn new(verbose: bool) -> Self {
        Self {
            verbose,
            ..Self::default()
        }
    }

    fn record(
        &mut self,
        session_id: String,
        identity: Option<String>,
        representation: RepresentationAuthority,
        metadata: &serde_json::Map<String, serde_json::Value>,
    ) {
        let stamp = classify_stamp_schema(metadata);
        let witness = classify_witness_format(metadata, &stamp);
        self.count_representation(representation);
        *self.stamp_schemas.entry(stamp.census_key()).or_default() += 1;
        *self
            .witness_formats
            .entry(witness.census_key())
            .or_default() += 1;
        if self.verbose {
            self.rows.push(CompatSessionRow {
                session_id,
                identity,
                representation,
                stamp,
                witness,
            });
        }
    }

    fn record_unreadable(
        &mut self,
        session_id: String,
        identity: Option<String>,
        representation: RepresentationAuthority,
        error: String,
    ) {
        self.count_representation(representation);
        if self.unreadable.len() < COMPAT_UNREADABLE_REPORT_CAP {
            self.unreadable.push((session_id, identity, error));
        } else {
            self.unreadable_overflow += 1;
        }
    }

    fn count_representation(&mut self, representation: RepresentationAuthority) {
        self.total += 1;
        match representation {
            RepresentationAuthority::HeadCanonical => self.head_canonical += 1,
            RepresentationAuthority::WholeBlob => self.whole_blob += 1,
        }
    }

    fn unreadable_total(&self) -> usize {
        self.unreadable.len() + self.unreadable_overflow
    }

    /// Any document whose stamp or witness evidence is present but does not
    /// minimally parse. Stored evidence that cannot be read is a fault worth
    /// a warning; the format a document is written in never is.
    fn has_malformed_evidence(&self) -> bool {
        self.stamp_schemas.contains_key(MALFORMED_CENSUS_KEY)
            || self.witness_formats.contains_key(MALFORMED_CENSUS_KEY)
    }
}

/// Outcome of one session-format row sweep.
enum CompatSweep {
    /// Session-bearing tables were censused (possibly zero rows).
    Censused,
    /// No session-bearing tables in this file — nothing to say.
    NoSessionTables,
    /// A session-bearing table exists but carries no metadata column —
    /// census impossible; stated explicitly instead of censusing garbage.
    PreEvidenceSchema(&'static str),
}

/// The session-format census over one session-bearing database (see the
/// module docs). Minimal raw-JSON field parses only; a refusing document is
/// reported with its error string and censuses as format-unknown.
fn census_session_format(
    db_path: &Path,
    store: CompatStore,
    identity_filter: Option<&str>,
    options: DoctorOptions,
    out: &mut StorageDiagnosis,
) {
    let Ok(conn) = meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
    else {
        return; // already reported by inspect_database
    };
    // One deferred read snapshot so the head and blob queries observe a
    // single view (a live blob-to-head migration cannot hide a session
    // between them). The first SELECT establishes the snapshot.
    let tx = match conn.unchecked_transaction() {
        Ok(tx) => tx,
        Err(err) => {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_DATABASE_UNREADABLE,
                    format!("cannot begin read-snapshot transaction: {err}"),
                )
                .with_path(db_path.to_path_buf()),
            );
            return;
        }
    };
    let mut census = CompatCensus::new(options.verbose);
    let result = match store {
        CompatStore::Sessions => census_sessions_store_rows(&tx, &mut census),
        CompatStore::Continuity => census_continuity_rows(&tx, identity_filter, &mut census),
        CompatStore::Runtime => census_runtime_rows(&tx, &mut census),
    };
    match result {
        Ok(CompatSweep::Censused) => emit_compat_census(store, db_path, &census, out),
        Ok(CompatSweep::NoSessionTables) => {}
        Ok(CompatSweep::PreEvidenceSchema(table)) => out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_STORAGE_COMPAT_CENSUS,
                format!(
                    "session-format census skipped ({} store): the '{table}' table \
                     carries no metadata column (schema predates checkpoint evidence)",
                    store.label()
                ),
            )
            .with_path(db_path.to_path_buf()),
        ),
        Err(err) => out.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DATABASE_UNREADABLE,
                format!("session-format census query failed: {err}"),
            )
            .with_path(db_path.to_path_buf()),
        ),
    }
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, rusqlite::Error> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row(
            "SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2",
            [table, column],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Compatibility rows of the meerkat session store: `session_heads` rows are
/// head-canonical, `sessions` rows without a head row are whole-blob (a head
/// row freezes the blob row into an archive nothing serves). Metadata comes
/// from the stores' own `metadata_json` columns — no `Session` decode.
fn census_sessions_store_rows(
    conn: &Connection,
    census: &mut CompatCensus,
) -> Result<CompatSweep, rusqlite::Error> {
    let heads_table = table_exists(conn, "session_heads")?;
    let sessions_table = table_exists(conn, "sessions")?;
    if !heads_table && !sessions_table {
        return Ok(CompatSweep::NoSessionTables);
    }
    if heads_table && !table_has_column(conn, "session_heads", "metadata_json")? {
        return Ok(CompatSweep::PreEvidenceSchema("session_heads"));
    }
    if sessions_table && !table_has_column(conn, "sessions", "metadata_json")? {
        return Ok(CompatSweep::PreEvidenceSchema("sessions"));
    }
    if heads_table {
        let mut statement = conn
            .prepare("SELECT session_id, metadata_json FROM session_heads ORDER BY session_id")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let metadata_json: JsonColumnBytes = row.get(1)?;
            match parse_metadata_map(&metadata_json.into_bytes()) {
                Ok(metadata) => census.record(
                    session_id,
                    None,
                    RepresentationAuthority::HeadCanonical,
                    &metadata,
                ),
                Err(error) => census.record_unreadable(
                    session_id,
                    None,
                    RepresentationAuthority::HeadCanonical,
                    error,
                ),
            }
        }
    }
    if sessions_table {
        let sql = if heads_table {
            "SELECT session_id, metadata_json FROM sessions \
             WHERE session_id NOT IN (SELECT session_id FROM session_heads) \
             ORDER BY session_id"
        } else {
            "SELECT session_id, metadata_json FROM sessions ORDER BY session_id"
        };
        let mut statement = conn.prepare(sql)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let metadata_json: JsonColumnBytes = row.get(1)?;
            match parse_metadata_map(&metadata_json.into_bytes()) {
                Ok(metadata) => census.record(
                    session_id,
                    None,
                    RepresentationAuthority::WholeBlob,
                    &metadata,
                ),
                Err(error) => census.record_unreadable(
                    session_id,
                    None,
                    RepresentationAuthority::WholeBlob,
                    error,
                ),
            }
        }
    }
    Ok(CompatSweep::Censused)
}

/// Compatibility rows of the continuity store: `continuity_session_heads`
/// rows are head-canonical (metadata inside the persisted head document),
/// `session_snapshots` rows without a head row are whole-blob (metadata
/// inside the persisted session document).
fn census_continuity_rows(
    conn: &Connection,
    identity_filter: Option<&str>,
    census: &mut CompatCensus,
) -> Result<CompatSweep, rusqlite::Error> {
    let heads_table = table_exists(conn, "continuity_session_heads")?;
    let snapshots_table = table_exists(conn, "session_snapshots")?;
    if !heads_table && !snapshots_table {
        return Ok(CompatSweep::NoSessionTables);
    }
    if heads_table {
        let mut statement = conn.prepare(
            "SELECT session_id, identity, head_json FROM continuity_session_heads \
             ORDER BY session_id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let identity: String = row.get(1)?;
            if identity_filter.is_some_and(|filter| filter != identity) {
                continue;
            }
            let head_json: Vec<u8> = row.get(2)?;
            match metadata_from_document_bytes(&head_json) {
                Ok(metadata) => census.record(
                    session_id,
                    Some(identity),
                    RepresentationAuthority::HeadCanonical,
                    &metadata,
                ),
                Err(error) => census.record_unreadable(
                    session_id,
                    Some(identity),
                    RepresentationAuthority::HeadCanonical,
                    error,
                ),
            }
        }
    }
    if snapshots_table {
        // A head row freezes the blob row into an archive nothing serves —
        // same canonical-representation rule the checkpoint census applies.
        let sql = if heads_table {
            "SELECT session_id, identity, data FROM session_snapshots \
             WHERE session_id NOT IN (SELECT session_id FROM continuity_session_heads) \
             ORDER BY session_id"
        } else {
            "SELECT session_id, identity, data FROM session_snapshots ORDER BY session_id"
        };
        let mut statement = conn.prepare(sql)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let identity: String = row.get(1)?;
            if identity_filter.is_some_and(|filter| filter != identity) {
                continue;
            }
            let data: Vec<u8> = row.get(2)?;
            match metadata_from_document_bytes(&data) {
                Ok(metadata) => census.record(
                    session_id,
                    Some(identity),
                    RepresentationAuthority::WholeBlob,
                    &metadata,
                ),
                Err(error) => census.record_unreadable(
                    session_id,
                    Some(identity),
                    RepresentationAuthority::WholeBlob,
                    error,
                ),
            }
        }
    }
    Ok(CompatSweep::Censused)
}

/// Compatibility rows of the runtime store: `runtime_session_snapshots`
/// rows are retained full-envelope session documents, kept across restarts
/// and decoded on the authoritative resume path, censused through the same
/// envelope extraction the continuity census uses rather than a decoder of
/// its own. Every row is whole-blob (the runtime store has no
/// head-canonical channel) and carries no identity; rows are keyed by
/// runtime id.
fn census_runtime_rows(
    conn: &Connection,
    census: &mut CompatCensus,
) -> Result<CompatSweep, rusqlite::Error> {
    if !table_exists(conn, "runtime_session_snapshots")? {
        return Ok(CompatSweep::NoSessionTables);
    }
    let mut statement = conn.prepare(
        "SELECT runtime_id, session_snapshot FROM runtime_session_snapshots \
         ORDER BY runtime_id",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let runtime_id: String = row.get(0)?;
        let data: Vec<u8> = row.get(1)?;
        match metadata_from_document_bytes(&data) {
            Ok(metadata) => census.record(
                runtime_id,
                None,
                RepresentationAuthority::WholeBlob,
                &metadata,
            ),
            Err(error) => census.record_unreadable(
                runtime_id,
                None,
                RepresentationAuthority::WholeBlob,
                error,
            ),
        }
    }
    Ok(CompatSweep::Censused)
}

/// Parse a raw `metadata_json` column value.
fn parse_metadata_map(bytes: &[u8]) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    serde_json::from_slice(bytes).map_err(|err| format!("metadata does not parse as JSON: {err}"))
}

/// Minimal metadata extraction from a persisted session-document or
/// session-head JSON payload: parse the raw JSON and take the top-level
/// `metadata` object. Deliberately NOT a `Session` decode — decoding runs
/// validation and can refuse; the census must classify documents restore
/// would refuse. A missing `metadata` field decodes as empty (the envelope's
/// own `#[serde(default)]` semantics), never as a fault.
fn metadata_from_document_bytes(
    bytes: &[u8],
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let document: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|err| format!("document does not parse as JSON: {err}"))?;
    if !document.is_object() {
        return Err("document is not a JSON object".to_string());
    }
    match document.get("metadata") {
        None => Ok(serde_json::Map::new()),
        Some(serde_json::Value::Object(metadata)) => Ok(metadata.clone()),
        Some(_) => Err("document 'metadata' field is not a JSON object".to_string()),
    }
}

fn census_map_display(map: &BTreeMap<String, usize>) -> String {
    if map.is_empty() {
        return "none".to_string();
    }
    map.iter()
        .map(|(key, count)| format!("{key}: {count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn emit_compat_census(
    store: CompatStore,
    db_path: &Path,
    census: &CompatCensus,
    out: &mut StorageDiagnosis,
) {
    // The census is descriptive: which format a document is written in is
    // never a fault. Warning only when stored format evidence cannot be
    // read — malformed stamp/witness fields, or a document that refuses the
    // minimal parse outright.
    let severity = if census.unreadable_total() == 0 && !census.has_malformed_evidence() {
        FindingSeverity::Info
    } else {
        FindingSeverity::Warning
    };
    let mut message = format!(
        "session-format census ({} store): {} session(s) — {} head-canonical, {} whole-blob; \
         checkpoint-stamp schema {{{}}}; transcript-history witness format {{{}}}",
        store.label(),
        census.total,
        census.head_canonical,
        census.whole_blob,
        census_map_display(&census.stamp_schemas),
        census_map_display(&census.witness_formats),
    );
    if census.unreadable_total() > 0 {
        message.push_str(&format!(
            "; {} document(s) censused as format-unknown",
            census.unreadable_total()
        ));
    }
    out.findings.push(
        StorageFinding::new(severity, FINDING_STORAGE_COMPAT_CENSUS, message)
            .with_path(db_path.to_path_buf()),
    );

    for row in &census.rows {
        let mut finding = StorageFinding::new(
            FindingSeverity::Info,
            FINDING_STORAGE_COMPAT_SESSION,
            format!(
                "session '{}': {} store, {} representation, checkpoint-stamp schema {}, \
                 transcript-history witness format {}",
                row.session_id,
                store.label(),
                row.representation.as_str(),
                row.stamp.display(),
                row.witness.display(),
            ),
        )
        .with_path(db_path.to_path_buf());
        if let Some(identity) = &row.identity {
            finding = finding.with_realm(identity.clone());
        }
        out.findings.push(finding);
    }

    for (session_id, identity, error) in &census.unreadable {
        let mut finding = StorageFinding::new(
            FindingSeverity::Warning,
            FINDING_STORAGE_COMPAT_SESSION_UNREADABLE,
            format!(
                "session '{session_id}' refused the minimal session-format parse \
                 ({error}); it censuses as format-unknown"
            ),
        )
        .with_path(db_path.to_path_buf());
        if let Some(identity) = identity {
            finding = finding.with_realm(identity.clone());
        }
        out.findings.push(finding);
    }
    if census.unreadable_overflow > 0 {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Warning,
                FINDING_STORAGE_COMPAT_SESSION_UNREADABLE,
                format!(
                    "{} additional unreadable session document(s) not listed individually \
                     ({} total)",
                    census.unreadable_overflow,
                    census.unreadable_total()
                ),
            )
            .with_path(db_path.to_path_buf()),
        );
    }
}

/// The on-disk object paths `ObjectStoreBlobStore` uses for a canonical blob
/// id: `objects/<key>.bin` (current) and `<first-2-hex>/<key>.json` (legacy
/// FS layout, still read through the fallback).
fn blob_object_exists(blobs_root: &Path, blob_id: &str) -> bool {
    if !is_valid_blob_id_value(blob_id) {
        return false;
    }
    let Some(key) = blob_id.strip_prefix("sha256:") else {
        return false;
    };
    if blobs_root
        .join("objects")
        .join(format!("{key}.bin"))
        .is_file()
    {
        return true;
    }
    let prefix = key.get(0..2).unwrap_or("xx");
    blobs_root
        .join(prefix)
        .join(format!("{key}.json"))
        .is_file()
}

/// Dangling console-frame → blob sweep: console frames carry blob references
/// in their JSON payload (`payload_json.blob_id`, e.g. `assistant_image`
/// frames); each referenced object is probed under the state dir's blob root.
fn sweep_console_blob_references(db_path: &Path, state_dir: &Path, out: &mut StorageDiagnosis) {
    let Ok(conn) = meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
    else {
        return; // already reported by inspect_database
    };
    match table_exists(&conn, "console_frames") {
        Ok(true) => {}
        Ok(false) => return,
        Err(_) => return,
    }

    let mut referenced: BTreeSet<String> = BTreeSet::new();
    let result = (|| -> Result<(), rusqlite::Error> {
        let mut statement = conn.prepare("SELECT payload_json FROM console_frames")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let payload_json: String = row.get(0)?;
            if let Ok(payload) = serde_json::from_str::<serde_json::Value>(&payload_json)
                && let Some(blob_id) = payload.get("blob_id").and_then(serde_json::Value::as_str)
            {
                referenced.insert(blob_id.to_string());
            }
        }
        Ok(())
    })();

    if let Err(err) = result {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DATABASE_UNREADABLE,
                format!("console frame blob sweep query failed: {err}"),
            )
            .with_path(db_path.to_path_buf()),
        );
        return;
    }

    let blobs_root = state_dir.join("blobs");
    let dangling: Vec<&String> = referenced
        .iter()
        .filter(|blob_id| !blob_object_exists(&blobs_root, blob_id))
        .collect();
    let total = dangling.len();
    for blob_id in dangling.iter().take(DANGLING_BLOB_REPORT_CAP) {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DANGLING_CONSOLE_BLOB_REFERENCE,
                format!("console frame references missing blob {blob_id}"),
            )
            .with_path(db_path.to_path_buf()),
        );
    }
    if total > DANGLING_BLOB_REPORT_CAP {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Error,
                FINDING_DANGLING_CONSOLE_BLOB_REFERENCE,
                format!(
                    "{} additional dangling console blob reference(s) not listed individually \
                     ({total} total)",
                    total - DANGLING_BLOB_REPORT_CAP
                ),
            )
            .with_path(db_path.to_path_buf()),
        );
    }
}

/// Blob-root inventory: current-layout object count plus the legacy sharded
/// FS layout census (`<blobs>/<first-2-hex>/<64-hex>.json`).
fn sweep_blob_root(state_dir: &Path, out: &mut StorageDiagnosis) {
    let blobs_root = state_dir.join("blobs");
    if !blobs_root.is_dir() {
        return;
    }

    let objects = count_files_in(&blobs_root.join("objects"));
    let mut legacy = 0usize;
    if let Ok(entries) = std::fs::read_dir(&blobs_root) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let is_shard_dir = path.is_dir()
                && name.len() == 2
                && name
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
            if is_shard_dir {
                legacy += count_files_in(&path);
            }
        }
    }

    out.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_BLOB_ROOT,
            format!("blob root ({objects} object(s), {legacy} legacy-layout file(s))"),
        )
        .with_path(blobs_root.clone()),
    );
    if legacy > 0 {
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_LEGACY_FS_BLOBS,
                format!(
                    "{legacy} blob object(s) remain in the legacy sharded FS layout \
                     (readable through the legacy fallback; migration lands in Phase M6)"
                ),
            )
            .with_path(blobs_root),
        );
    }
}

fn count_files_in(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().is_file())
                .count()
        })
        .unwrap_or(0)
}

/// Per-realm memory database inventory inside one agent-memory root
/// (`<root>/<pct-encoded-realm>.sqlite3`, feature-owned relative layout):
/// the launch mob's realm files, directly in the root, then those of each
/// mob the launch hosts beside it ([`memory_store_dirs`]).
///
/// A realm file whose storage of review-by times is of a later version
/// than this build knows gets a warning
/// ([`FINDING_MEMORY_REVIEW_BY_LATER_VERSION`]) in the words the memory
/// store logs when it opens such a file.
fn sweep_memory_root(
    memory_root: &Path,
    left_out: &MobStoresLeftOut,
    entry: &mut StorageInventoryEntry,
    out: &mut StorageDiagnosis,
) {
    let known_version = crate::memory::sqlite_store::review_by::REVIEW_BY_STORAGE_VERSION;
    for store_dir in memory_store_dirs_swept(memory_root, left_out) {
        for db_path in realm_databases_in(&store_dir) {
            let inventory = inspect_database(&db_path, MEMORY_LEDGER_DOMAINS, out);
            let stored_version = inventory
                .domains
                .iter()
                .find(|(domain, _)| domain == MEMORY_REVIEW_BY_LEDGER_DOMAIN)
                .and_then(|(_, version)| *version);
            if let Some(stored_version) = stored_version
                && stored_version > known_version
            {
                out.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Warning,
                        FINDING_MEMORY_REVIEW_BY_LATER_VERSION,
                        crate::identity_first::agent_memory::review_by_later_storage_sentence(
                            stored_version,
                            known_version,
                        ),
                    )
                    .with_path(db_path),
                );
            }
            entry.databases.push(inventory);
        }
    }
}

/// Filesystem artifact sweep: `*.mfence` fence locks and their `*.mpresence`
/// presence locks, the state-directory runtime lock, `*.pre-*` migration
/// backups, `*.corrupt-*` quarantines (all inventory-grade). A file
/// `left_out` answers for is not reported: the child root and the memory
/// directory of a hosted mob are swept with stores left out
/// ([`MobStoresLeftOut::artifact_of_a_store`],
/// [`MobStoresLeftOut::artifact_of_a_memory_dir`]).
///
/// `pruned_from` is the state directory whose `meta_gateway storage-prune`
/// listing holds the registered artifacts of `dir`, when one does: the
/// finding of a backup or a quarantined file then names the verb with that
/// directory ([`registered_artifact_message`]).
fn sweep_artifacts(
    dir: &Path,
    pruned_from: Option<&Path>,
    left_out: impl Fn(&Path) -> bool,
    out: &mut StorageDiagnosis,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| !left_out(path))
        .collect();
    files.sort();
    for file in files {
        let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.ends_with(".mfence") {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_MAINTENANCE_FENCE_LOCK,
                    "maintenance-fence lock file (created by normal per-operation guards; held \
                     exclusively only during offline maintenance)",
                )
                .with_path(file.clone()),
            );
        } else if name.ends_with(".mpresence") {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_MAINTENANCE_FENCE_LOCK,
                    "presence lock file (held shared by connections kept open across \
                     operations; maintenance creates it next to every database it fences \
                     and holds it exclusively after the fence lock)",
                )
                .with_path(file.clone()),
            );
        } else if name == crate::storage_layout::STATE_DIR_LOCK_FILE_NAME {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_STATE_DIR_LOCK,
                    "state-directory runtime lock file (held while a Meta runtime uses this \
                     directory; it stays in place between runs)",
                )
                .with_path(file.clone()),
            );
        } else if crate::storage_migrate::is_registered_backup_artifact_name(name) {
            // Strict full-shape validation, shared with the prune verb — a
            // loose `.pre-` substring match would misreport user files like
            // `notes.pre-release` as registered backups.
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_BACKUP_ARTIFACT,
                    registered_artifact_message(
                        "migration backup artifact (`*.pre-<version>-<timestamp>`)",
                        &file,
                        pruned_from,
                    ),
                )
                .with_path(file.clone()),
            );
        } else if crate::storage_migrate::is_registered_quarantine_artifact_name(name) {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Info,
                    FINDING_QUARANTINE_ARTIFACT,
                    registered_artifact_message(
                        "quarantined corrupt file (kept for inspection)",
                        &file,
                        pruned_from,
                    ),
                )
                .with_path(file.clone()),
            );
        }
    }
}

/// The message of a registered maintenance artifact's finding: `what` it
/// is, then its size and its age, the two numbers `meta_gateway
/// storage-prune` prints for it, and that verb with the state directory to
/// give it. A registered artifact takes space until somebody removes it,
/// and nothing removes one but that verb.
///
/// The verb lists a state directory's root and its memory roots
/// ([`crate::storage_migrate::enumerate_state_dir_artifacts`]). Where its
/// listing does not hold the artifact's directory (`pruned_from` is `None`:
/// the directory of the hosted mobs' stores), the finding says so and
/// sends nobody to the verb.
fn registered_artifact_message(what: &str, file: &Path, pruned_from: Option<&Path>) -> String {
    let (bytes, age_days) = crate::storage_migrate::artifact_size_and_age_days(file);
    match pruned_from {
        Some(state_dir) => format!(
            "{what}: {bytes} bytes, {age_days} day(s) old; `meta_gateway storage-prune \
             --state-dir {}` removes registered artifacts by age (a dry run unless `--apply`)",
            state_dir.display()
        ),
        None => format!(
            "{what}: {bytes} bytes, {age_days} day(s) old; `meta_gateway storage-prune` does not \
             list this directory"
        ),
    }
}

/// The first-boot manifest: one finding per row
/// `storage-migrate-native` left for the gateway to carry out, with Core's
/// verdict on it from the state directory's mob store
/// ([`crate::identity_first::FirstBootRow::state_in`]). A row Core shows done
/// leaves the file at the gateway's next roster compile; a row Core
/// contradicts blocks that identity's wake. A manifest the reader refuses
/// blocks every wake until it reads.
fn sweep_first_boot_manifest(state_dir: &Path, out: &mut StorageDiagnosis) {
    let manifest = match FirstBootManifest::read(state_dir) {
        Ok(None) => return,
        Ok(Some(manifest)) => manifest,
        Err(error) => {
            out.findings.push(
                StorageFinding::new(
                    FindingSeverity::Error,
                    FINDING_FIRST_BOOT_MANIFEST_UNREADABLE,
                    format!(
                        "first-boot manifest refused ({}); the gateway wakes no identity until \
                         it reads. Restore the manifest storage-migrate-native wrote",
                        error.refusal()
                    ),
                )
                .with_path(error.path().to_path_buf()),
            );
            return;
        }
    };
    let manifest_path = FirstBootManifest::path(state_dir);
    // The mob store the directory's mob lives in, found as the migration's
    // census finds it: the gateways' event_log.sqlite3, or an embedded
    // application's store under the name its composition manifest gives.
    let history = match crate::storage_migrate_native::census::state_dir_mob_store(state_dir) {
        Ok(Some(mob_store)) => read_member_binding_history_blocking(&mob_store),
        Ok(None) => Err(
            "the state directory holds no durable mob store, so Core keeps no binding to \
             compare (in-memory mob storage)"
                .to_owned(),
        ),
        Err(detail) => Err(detail),
    };
    for row in manifest.rows() {
        let (severity, verdict) = match &history {
            Ok(history) => match row.state_in(history) {
                FirstBootRowState::Done => (
                    FindingSeverity::Info,
                    "Core's history shows it carried out; the gateway's next roster compile \
                     removes it"
                        .to_string(),
                ),
                FirstBootRowState::ToDo => (
                    FindingSeverity::Info,
                    "to carry out by the roster compile that lists the identity, before \
                     anything wakes it"
                        .to_string(),
                ),
                FirstBootRowState::Contradicted { detail, .. } => (
                    FindingSeverity::Error,
                    format!(
                        "Core's history contradicts it ({detail}); the identity's wake is \
                         refused until an operator reviews the mob store"
                    ),
                ),
            },
            Err(detail) => (
                FindingSeverity::Warning,
                format!("Core's verdict is unavailable: {detail}"),
            ),
        };
        out.findings.push(
            StorageFinding::new(
                severity,
                FINDING_FIRST_BOOT_ROW_PENDING,
                format!(
                    "first-boot {} row for identity {} (session {}): {verdict}",
                    row.kind(),
                    row.identity(),
                    row.session()
                ),
            )
            .with_path(manifest_path.clone()),
        );
    }
}

/// Core's member history of the mob store at `mob_store`, read on a thread
/// of its own ([`block_on_core_read`]). The reader opens the store read-only
/// and never creates it.
fn read_member_binding_history_blocking(
    mob_store: &Path,
) -> Result<meerkat_mob::MemberBindingHistory, String> {
    let mob_store = mob_store.to_path_buf();
    block_on_core_read(
        "storage-doctor-member-history",
        "the member history reader",
        move || async move {
            meerkat_mob::MobStorage::read_member_binding_history(&mob_store)
                .await
                .map_err(|error| error.to_string())
        },
    )
}

/// Run one of Core's async store reads to its end on a thread of its own,
/// on a current-thread runtime: Core's readers are async, this sweep is
/// synchronous, and its caller may already run inside a runtime. `reader`
/// names the read in the errors of the thread itself.
fn block_on_core_read<T, F, Fut>(thread_name: &str, reader: &str, read: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let starting = format!("starting {reader} failed");
    let panicked = format!("{reader} panicked");
    let thread = std::thread::Builder::new()
        .name(thread_name.to_string())
        .spawn({
            let starting = starting.clone();
            move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| format!("{starting}: {error}"))?;
                runtime.block_on(read())
            }
        })
        .map_err(|error| format!("{starting}: {error}"))?;
    thread.join().unwrap_or_else(|_| Err(panicked))
}

/// The releases that do not read what the rollback census counts, as its
/// findings name them: inside a sentence, and at its start.
const ROLLBACK_TARGET: &str = "a release on Core 0.9.8 or earlier (Meta 0.9.7 or earlier)";
const ROLLBACK_TARGET_SENTENCE: &str = "A release on Core 0.9.8 or earlier (Meta 0.9.7 or earlier)";

/// The rollback census of one state directory (see the module docs): the
/// sessions at the operator-instruction envelope and the sessions of the
/// runtime store that hold their own operator-instruction entry after a
/// conversation row, then, over the directory's own mob store and its
/// child mob journals, the events at the operator-instruction mob event
/// schema and the identity-store rows of schema version 2 and later, then
/// the mobs the host created beside its launch mob. Read-only, Info, counts
/// only. The census of entries after a conversation row gives its count
/// and, per model the sessions' stored metadata names, the count over all
/// those sessions; it names no member, mob or session. A child mob's
/// journal that `left_out` names is not among the stores the three censuses
/// over mob stores read, so each of their totals is of the stores the
/// diagnosis holds.
fn census_rollback(state_dir: &Path, left_out: &MobStoresLeftOut, out: &mut StorageDiagnosis) {
    census_operator_instruction_envelope(state_dir, out);
    census_operator_instruction_late_entries(state_dir, out);
    let stores = RollbackCensusStores::of(state_dir, left_out);
    census_operator_instruction_mob_events(state_dir, &stores, out);
    census_identity_store_rows(state_dir, &stores, out);
    census_host_created_mobs(state_dir, &stores, out);
}

/// The mob stores the rollback census reads.
struct RollbackCensusStores {
    /// The directory's own mob store, found as the migration's census finds
    /// it (the gateways' `event_log.sqlite3`, or an embedded application's
    /// store under the name its composition manifest gives): `Ok(None)` for
    /// in-memory mob storage, and `Err` with why it could not be found.
    own: Result<Option<PathBuf>, String>,
    /// Each child mob's journal under the child root (not its realm-scoped
    /// profile or custody database).
    children: Vec<PathBuf>,
}

impl RollbackCensusStores {
    fn of(state_dir: &Path, left_out: &MobStoresLeftOut) -> Self {
        Self {
            own: crate::storage_migrate_native::census::state_dir_mob_store(state_dir),
            children: crate::child_mob_storage::child_mob_databases(state_dir)
                .into_iter()
                .filter(|database| {
                    crate::child_mob_storage::ChildMobDatabase::classify(database)
                        == crate::child_mob_storage::ChildMobDatabase::MobEventLog
                })
                .filter(|database| !left_out.store(database))
                .collect(),
        }
    }

    /// Every store found, the directory's own first (marked `true`).
    fn found(&self) -> Vec<(PathBuf, bool)> {
        let own = match &self.own {
            Ok(Some(own)) => Some((own.clone(), true)),
            Ok(None) | Err(_) => None,
        };
        own.into_iter()
            .chain(self.children.iter().map(|child| (child.clone(), false)))
            .collect()
    }
}

/// The note that a census total is partial, when `uncounted` files (named
/// `what`) could not be counted; empty otherwise.
fn partial_note(uncounted: usize, what: &str) -> String {
    if uncounted == 0 {
        String::new()
    } else {
        format!("; {uncounted} {what} could not be counted, so the total is partial")
    }
}

/// The census of the sessions in `runtime.sqlite` written at the
/// operator-instruction envelope, by Core's census rule.
fn census_operator_instruction_envelope(state_dir: &Path, out: &mut StorageDiagnosis) {
    let envelope =
        meerkat_core::generated::session_persistence_version_authority::session_envelope_version_for_document(
            true,
        );
    let runtime = state_dir.join(crate::storage_layout::RUNTIME_DB_FILE_NAME);
    let (sessions, uncounted) = if runtime.is_file() {
        match count_operator_instruction_sessions(&runtime) {
            Ok(0) => (0, 0),
            Ok(sessions) => {
                out.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Info,
                        FINDING_OPERATOR_INSTRUCTION_ENVELOPE,
                        format!(
                            "{sessions} session(s) of this runtime store at session envelope \
                             {envelope}: {ROLLBACK_TARGET} refuses each of them until a \
                             roll-forward"
                        ),
                    )
                    .with_path(runtime.clone()),
                );
                (sessions, 0)
            }
            Err(error) => {
                out.findings.push(
                    StorageFinding::new(
                        FindingSeverity::Info,
                        FINDING_OPERATOR_INSTRUCTION_ENVELOPE,
                        format!(
                            "the sessions of this runtime store at session envelope {envelope} \
                             could not be counted: {error}"
                        ),
                    )
                    .with_path(runtime.clone()),
                );
                (0, 1)
            }
        }
    } else {
        (0, 0)
    };
    let mut message = format!(
        "operator-instruction census: {sessions} session(s) of runtime.sqlite at session \
         envelope {envelope}"
    );
    if !runtime.is_file() {
        message.push_str(" (the state directory holds no runtime.sqlite)");
    }
    if sessions > 0 {
        message.push_str(&format!(
            ". A session is written at envelope {envelope} once its document holds \
             operator-instruction entries (or the recorded instruction state), a rewrite record \
             that moved an instruction activation row, or a retired instruction activation \
             body; {ROLLBACK_TARGET} refuses such a session until a roll-forward, so its \
             identity does not resume after a rollback to such a release"
        ));
    }
    message.push_str(&partial_note(uncounted, "runtime store"));
    out.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_OPERATOR_INSTRUCTION_ENVELOPE,
            message,
        )
        .with_path(state_dir.to_path_buf()),
    );
}

/// The sessions of the runtime store at `db_path` at the
/// operator-instruction envelope, in one read snapshot.
fn count_operator_instruction_sessions(db_path: &Path) -> Result<usize, String> {
    let conn = meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
        .map_err(|error| error.to_string())?;
    let snapshot = conn
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    meerkat_store::doctor::operator_instruction_envelope_sessions(&snapshot)
        .map(|sessions| sessions.len())
        .map_err(|error| error.to_string())
}

/// The count of the sessions in `runtime.sqlite` that hold their own
/// operator-instruction entry after a conversation row, by Core's census
/// rule: one finding on the runtime store when it holds any, with the
/// count and the count per recorded model, and one when the store could not
/// be read. A directory without such a session, or without a runtime store,
/// gets no finding.
fn census_operator_instruction_late_entries(state_dir: &Path, out: &mut StorageDiagnosis) {
    let runtime = state_dir.join(crate::storage_layout::RUNTIME_DB_FILE_NAME);
    if !runtime.is_file() {
        return;
    }
    let message = match late_entry_sessions_by_model(&runtime) {
        Ok((current, provisional)) => {
            let mut descriptions = Vec::new();
            if !current.is_empty() {
                descriptions.push(format!(
                    "{} session(s) of this runtime store hold their own operator-instruction entry after a conversation row ({}): current transcripts.",
                    current.values().sum::<usize>(), census_map_display(&current)
                ));
            }
            if !provisional.is_empty() {
                descriptions.push(format!(
                    "{} session(s) have provisional content with their own operator-instruction entry after a conversation row ({}). This is not a committed boundary; its model matters if recovery adopts it. The two counts may overlap.",
                    provisional.values().sum::<usize>(), census_map_display(&provisional)
                ));
            }
            if descriptions.is_empty() {
                return;
            }
            format!(
                "{} An earlier release that does not place such an entry ahead of the conversation refuses to resume a session with that entry in its current transcript when its model takes System rows only ahead of the conversation (`supports_mid_conversation_system_messages` is false or the catalog does not know the model). The store records no model capability, so this census cannot tell which sessions that release refuses.",
                descriptions.join(" ")
            )
        }
        Err(error) => format!(
            "the sessions of this runtime store that hold their own operator-instruction entry \
             after a conversation row could not be counted: {error}"
        ),
    };
    out.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
            message,
        )
        .with_path(runtime),
    );
}

/// The sessions of the runtime store at `db_path` that hold their own
/// operator-instruction entry after a conversation row, counted per model
/// their heads or documents record (a gateway's sessions are heads of the
/// co-tenant session store, with their metadata out of line), in one read
/// snapshot. By Core's census rule a session is counted from its current
/// record: a kept document is counted only for a session that has no
/// current record and no authority row. Where the live rows of a session
/// cannot be read as the session store serves them, Core's census counts
/// nothing for the store and names the session; this finding names no
/// session, so the error says that a session could not be read and keeps
/// its id and its strand out.
type LateEntryModels = BTreeMap<String, usize>;

fn late_entry_sessions_by_model(
    db_path: &Path,
) -> Result<(LateEntryModels, LateEntryModels), String> {
    let conn = meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
        .map_err(|error| error.to_string())?;
    let snapshot = conn
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    let sessions =
        meerkat_store::doctor::operator_instruction_entry_after_conversation_sessions(&snapshot)
            .map_err(|error| match error {
                meerkat_store::doctor::LateEntryCensusError::Sql(error) => error.to_string(),
                meerkat_store::doctor::LateEntryCensusError::UnresolvedLiveRows { .. } => {
                    "the live rows of one session cannot be read as the session store serves \
                     them, so no session of the store is counted"
                        .to_string()
                }
                _ => "the sessions of the store could not be counted".to_string(),
            })?;
    let counts = |group: &BTreeMap<String, meerkat_store::doctor::LateEntrySessionModel>| {
        let mut models = BTreeMap::new();
        for model in group.values() {
            *models.entry(model.label().to_owned()).or_insert(0) += 1;
        }
        models
    };
    Ok((counts(sessions.current()), counts(sessions.provisional())))
}

/// The census of the mob events at the operator-instruction mob event
/// schema, by Core's census rule.
fn census_operator_instruction_mob_events(
    state_dir: &Path,
    stores: &RollbackCensusStores,
    out: &mut StorageDiagnosis,
) {
    let schema = meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION;
    let mut total = 0_u64;
    let mut counted = 0_usize;
    let mut with_events = 0_usize;
    let mut uncounted = 0_usize;
    if let Err(detail) = &stores.own {
        uncounted += 1;
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS,
                format!(
                    "the state directory's own mob journal could not be found, so it was not \
                     counted: {detail}"
                ),
            )
            .with_path(state_dir.to_path_buf()),
        );
    }
    for (journal, own) in stores.found() {
        let message = match count_operator_instruction_mob_events(&journal) {
            Ok(0) => {
                counted += 1;
                continue;
            }
            Ok(events) => {
                counted += 1;
                with_events += 1;
                total += events;
                if own {
                    format!(
                        "the state directory's own mob journal holds {events} event(s) at mob \
                         event schema {schema}: its mob recorded operator instructions, and \
                         {ROLLBACK_TARGET} does not start that mob. The journal is not in mobs/: \
                         removing it removes the whole mob, so a rollback to such a release is \
                         not available without losing the mob"
                    )
                } else {
                    format!(
                        "this child mob's journal holds {events} event(s) at mob event schema \
                         {schema}: the mob recorded operator instructions, and {ROLLBACK_TARGET} \
                         refuses this journal and stops restoring every child mob of the state \
                         directory at it. Destroy the mob, or move this database out of mobs/, \
                         before a rollback to such a release"
                    )
                }
            }
            Err(error) => {
                uncounted += 1;
                format!(
                    "the events of this mob journal at mob event schema {schema} could not be \
                     counted: {error}"
                )
            }
        };
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS,
                message,
            )
            .with_path(journal),
        );
    }
    let mut message = format!(
        "operator-instruction census: {total} mob event(s) at mob event schema {schema} in \
         {with_events} of {counted} mob journal(s)"
    );
    if total > 0 {
        message.push_str(&format!(
            ". {ROLLBACK_TARGET_SENTENCE} refuses a journal that holds them and stops \
             restoring every mob of the state directory at it; each such journal has a finding \
             of its own"
        ));
    }
    message.push_str(&partial_note(uncounted, "mob journal(s)"));
    out.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS,
            message,
        )
        .with_path(state_dir.to_path_buf()),
    );
}

/// The events of the mob journal at `db_path` at the operator-instruction
/// mob event schema.
fn count_operator_instruction_mob_events(db_path: &Path) -> Result<u64, String> {
    let conn = meerkat_sqlite::open(db_path, meerkat_sqlite::ConnectionProfile::ReadOnly)
        .map_err(|error| error.to_string())?;
    meerkat_store::doctor::operator_instruction_mob_events(&conn).map_err(|error| error.to_string())
}

/// The census of the identity-store rows of schema version 2 and later,
/// counted by Core's mob store reader, and from the same read the census of
/// the rows that hold a tool choice of their own
/// ([`FINDING_IDENTITY_TOOL_CHOICES`]).
fn census_identity_store_rows(
    state_dir: &Path,
    stores: &RollbackCensusStores,
    out: &mut StorageDiagnosis,
) {
    let mut total = meerkat_mob::IdentityRecordRows::default();
    let mut choices = 0_usize;
    let mut with_choices = 0_usize;
    let mut counted = 0_usize;
    let mut with_rows = 0_usize;
    let mut uncounted = 0_usize;
    // The findings of the tool choice census, reported after the row
    // census's own.
    let mut tool_choices = Vec::new();
    if let Err(detail) = &stores.own {
        uncounted += 1;
        out.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                FINDING_IDENTITY_STORE_ROWS,
                format!(
                    "the state directory's own mob store could not be found, so it was not \
                     counted: {detail}"
                ),
            )
            .with_path(state_dir.to_path_buf()),
        );
    }
    let found = stores.found();
    let paths: Vec<PathBuf> = found.iter().map(|(path, _)| path.clone()).collect();
    let rows = match count_identity_store_rows(paths) {
        Ok(rows) => rows,
        Err(error) => found.iter().map(|_| Err(error.clone())).collect(),
    };
    for ((store, _), rows) in found.into_iter().zip(rows) {
        let message = match rows {
            Ok(census) if census.rows.created_rows == 0 => {
                counted += 1;
                continue;
            }
            Ok(census) => {
                let rows = census.rows;
                counted += 1;
                with_rows += 1;
                with_choices += usize::from(census.tool_choices != 0);
                choices += census.tool_choices;
                total += rows;
                tool_choices.push(
                    StorageFinding::new(
                        FindingSeverity::Info,
                        FINDING_IDENTITY_TOOL_CHOICES,
                        format!(
                            "{} identity-store row(s) of this mob store hold a tool choice of \
                             their own ({} unreadable, for which that is not known)",
                            census.tool_choices, rows.unreadable
                        ),
                    )
                    .with_path(store.clone()),
                );
                format!(
                    "{} identity-store row(s) of schema version 2 or later in this mob store ({} \
                     archived, {} tombstone(s), {} unreadable): {ROLLBACK_TARGET} does not read \
                     them",
                    rows.created_rows, rows.archived, rows.tombstones, rows.unreadable
                )
            }
            Err(error) => {
                uncounted += 1;
                format!("the identity-store rows of this mob store could not be counted: {error}")
            }
        };
        out.findings.push(
            StorageFinding::new(FindingSeverity::Info, FINDING_IDENTITY_STORE_ROWS, message)
                .with_path(store),
        );
    }
    let mut message = format!(
        "identity-store census: {} row(s) of schema version 2 or later in {with_rows} of \
         {counted} mob store(s): {} archived, {} tombstone(s), {} unreadable",
        total.created_rows, total.archived, total.tombstones, total.unreadable
    );
    if total.created_rows > 0 {
        message.push_str(&format!(
            ". These are the rows of store-owned identities and the tombstones of removed \
             names: {ROLLBACK_TARGET} does not read them, and this release has no step that \
             deletes them, so a rollback to such a release is not supported while the total is \
             above 0"
        ));
    }
    message.push_str(&partial_note(uncounted, "mob store(s)"));
    out.findings.push(
        StorageFinding::new(FindingSeverity::Info, FINDING_IDENTITY_STORE_ROWS, message)
            .with_path(state_dir.to_path_buf()),
    );

    out.findings.append(&mut tool_choices);
    let mut message = format!(
        "identity tool choice census: {} identity-store row(s) hold a tool choice of their own \
         in {with_choices} of {counted} mob store(s) ({} unreadable, for which that is not known)",
        choices, total.unreadable
    );
    if choices > 0 {
        message
            .push_str(". These are saved choices, not a count of tools available to live members");
    }
    message.push_str(&partial_note(uncounted, "mob store(s)"));
    out.findings.push(
        StorageFinding::new(
            FindingSeverity::Info,
            FINDING_IDENTITY_TOOL_CHOICES,
            message,
        )
        .with_path(state_dir.to_path_buf()),
    );
}

/// The identity-store rows of each mob store in `stores`, summed over its
/// mobs, read by Core's read-only reader on a thread of its own
/// ([`block_on_core_read`]), in order.
fn count_identity_store_rows(
    stores: Vec<PathBuf>,
) -> Result<Vec<Result<meerkat_mob::IdentityStoreRowCensus, String>>, String> {
    block_on_core_read(
        "storage-doctor-identity-rows",
        "the identity-store row reader",
        move || async move {
            let mut counted = Vec::with_capacity(stores.len());
            for store in &stores {
                counted.push(
                    meerkat_mob::MobStorage::read_identity_store_row_census(store)
                        .await
                        .map(|mobs| {
                            mobs.into_values()
                                .sum::<meerkat_mob::IdentityStoreRowCensus>()
                        })
                        .map_err(|error| error.to_string()),
                );
            }
            Ok(counted)
        },
    )
}

/// The releases that host no mob beside the launch mob, as the census of
/// the mobs a host created names them: inside a sentence, and at its start.
const HOSTED_MOBS_ROLLBACK_TARGET: &str =
    "a release from before a gateway hosted mobs beside its launch mob";
const HOSTED_MOBS_ROLLBACK_TARGET_SENTENCE: &str =
    "A release from before a gateway hosted mobs beside its launch mob";

/// The census of the mobs the host created beside its launch mob: the mob
/// stores under `mobs/` whose creation record, read by Core's read-only
/// reader, names the host. The state directory's own mob store holds the
/// launch mob and is never counted, wherever it lies.
fn census_host_created_mobs(
    state_dir: &Path,
    stores: &RollbackCensusStores,
    out: &mut StorageDiagnosis,
) {
    let own = stores.own.as_ref().ok().and_then(Option::as_ref);
    let children: Vec<PathBuf> = stores
        .children
        .iter()
        .filter(|child| Some(*child) != own)
        .cloned()
        .collect();
    let creations = match read_mob_creations(children.clone()) {
        Ok(creations) => creations,
        Err(error) => children.iter().map(|_| Err(error.clone())).collect(),
    };
    let mut total = 0_usize;
    let mut counted = 0_usize;
    let mut uncounted = 0_usize;
    for (store, creation) in children.into_iter().zip(creations) {
        let message = match creation {
            Ok(meerkat_mob::StoredMobCreation::Recorded(meerkat_mob::MobProvenance::Host)) => {
                counted += 1;
                total += 1;
                format!(
                    "this mob store holds a mob the host created beside its launch mob: \
                     {HOSTED_MOBS_ROLLBACK_TARGET} restores it as a plain mob, without Meta's \
                     identity plane. To keep it from running there, destroy the mob, or move \
                     this database out of mobs/, before a rollback to such a release"
                )
            }
            Ok(meerkat_mob::StoredMobCreation::PredatesCreationRecords) => {
                uncounted += 1;
                "this mob store predates creation records: who created its mob is recorded \
                 nowhere, so it is not counted. An earlier release wrote it and no later one \
                 has opened it for writing since"
                    .to_string()
            }
            // The two answers that count with no finding of their own: a
            // store that holds no mob, and a mob another creator made.
            Ok(
                meerkat_mob::StoredMobCreation::NoMob | meerkat_mob::StoredMobCreation::Recorded(_),
            ) => {
                counted += 1;
                continue;
            }
            // The answer is open to additions: one this census does not
            // know is never counted in silence.
            Ok(_) => {
                uncounted += 1;
                "the creation record of this mob store gave an answer this census does not \
                 know, so it is not counted"
                    .to_string()
            }
            Err(error) => {
                uncounted += 1;
                format!("who created the mob of this mob store could not be read: {error}")
            }
        };
        out.findings.push(
            StorageFinding::new(FindingSeverity::Info, FINDING_HOST_CREATED_MOBS, message)
                .with_path(store),
        );
    }
    let mut message = format!(
        "hosted-mob census: {total} mob(s) the host created beside its launch mob in {counted} \
         mob store(s) under mobs/"
    );
    if total > 0 {
        message.push_str(&format!(
            ". {HOSTED_MOBS_ROLLBACK_TARGET_SENTENCE} restores each of them as a plain mob, \
             without Meta's identity plane; each such store has a finding of its own"
        ));
    }
    message.push_str(&partial_note(uncounted, "mob store(s)"));
    out.findings.push(
        StorageFinding::new(FindingSeverity::Info, FINDING_HOST_CREATED_MOBS, message)
            .with_path(state_dir.to_path_buf()),
    );
}

/// What the creation record of each mob store in `stores` says, read by
/// Core's read-only reader on a thread of its own ([`block_on_core_read`]),
/// in order: who created its mob, that it holds none, or that it predates
/// creation records.
fn read_mob_creations(
    stores: Vec<PathBuf>,
) -> Result<Vec<Result<meerkat_mob::StoredMobCreation, String>>, String> {
    block_on_core_read(
        "storage-doctor-mob-creations",
        "the mob creation reader",
        move || async move {
            let mut creations = Vec::with_capacity(stores.len());
            for store in &stores {
                creations.push(
                    meerkat_mob::MobStorage::read_creation_provenance(store)
                        .await
                        .map_err(|error| error.to_string()),
                );
            }
            Ok(creations)
        },
    )
}

/// Rows for the ledger domain of the review-by times in a realm's memory
/// database.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod review_by_domain_tests;

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::storage_health::BlobDurability;
    use meerkat_core::{Message, Session, UserMessage};

    fn scope(roots: &[&Path]) -> DiagnoseScope {
        DiagnoseScope::new(roots.iter().map(|root| root.to_path_buf()).collect())
    }

    fn codes(diagnosis: &StorageDiagnosis) -> Vec<&str> {
        diagnosis.findings.iter().map(|f| f.code.as_str()).collect()
    }

    /// A gateway-shaped directory keeps its mob in event_log.sqlite3: the
    /// first-boot sweep reads Core's verdict for each pending row from that
    /// store, here a released 0.9.3 gateway's, whose last bindings name the
    /// rows' sessions.
    #[test]
    fn first_boot_rows_read_the_gateway_mob_store() {
        use crate::identity_first::{AgentIdentity, FirstBootManifest, FirstBootRow};
        let dir = tempfile::tempdir().unwrap();
        let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/meta_093_gateway_states/s1-roster.tar.gz");
        tar::Archive::new(flate2::read::GzDecoder::new(
            std::fs::File::open(archive).unwrap(),
        ))
        .unpack(dir.path())
        .unwrap();
        assert!(dir.path().join("event_log.sqlite3").is_file());
        let row = |identity: &str, session: &str| FirstBootRow::Resume {
            identity: AgentIdentity::parse(identity).unwrap(),
            session: meerkat_core::types::SessionId::parse(session).unwrap(),
        };
        FirstBootManifest::write_new(
            dir.path(),
            vec![
                row("agent:k1-alpha", "01a15366-b8d9-7213-970f-da32f39f4b42"),
                row("agent:k1-beta", "01a15366-b8dc-7880-a832-447425bcc038"),
            ],
        )
        .unwrap();

        let diagnosis = diagnose_state_dir_blocking(&scope(&[dir.path()]), None);
        let rows: Vec<&StorageFinding> = diagnosis
            .findings
            .iter()
            .filter(|finding| finding.code == FINDING_FIRST_BOOT_ROW_PENDING)
            .collect();
        assert_eq!(rows.len(), 2, "{:#?}", diagnosis.findings);
        for finding in rows {
            assert!(
                finding.message.contains("carried out"),
                "Core's verdict from event_log.sqlite3: {finding:#?}"
            );
        }
    }

    fn create_db_with_table(path: &Path, ddl: &str) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(ddl).unwrap();
    }

    const CONTINUITY_DDL: &str = "CREATE TABLE session_snapshots (
        session_id     TEXT PRIMARY KEY,
        identity       TEXT NOT NULL,
        generation     INTEGER NOT NULL,
        checkpoint_version INTEGER NOT NULL,
        fencing_token  INTEGER NOT NULL,
        data           BLOB NOT NULL
    )";

    const CONSOLE_DDL: &str = "CREATE TABLE console_frames (
        cursor_seq INTEGER PRIMARY KEY AUTOINCREMENT,
        id TEXT NOT NULL UNIQUE,
        dedupe_key TEXT NOT NULL UNIQUE,
        payload_json TEXT NOT NULL
    )";

    fn insert_snapshot(conn: &Connection, session_id: &str, identity: &str, data: &[u8]) {
        conn.execute(
            "INSERT INTO session_snapshots (session_id, identity, generation, \
             checkpoint_version, fencing_token, data) VALUES (?1, ?2, 1, 1, 1, ?3)",
            rusqlite::params![session_id, identity, data],
        )
        .unwrap();
    }

    fn unstamped_session_payload() -> (String, Vec<u8>) {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("hello")));
        (
            session.id().to_string(),
            serde_json::to_vec(&session).unwrap(),
        )
    }

    #[tokio::test]
    async fn healthy_state_dir_inventories_without_errors() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        create_db_with_table(
            &state.join("sessions.db"),
            "CREATE TABLE sessions (session_id TEXT PRIMARY KEY)",
        );
        create_db_with_table(
            &state.join("runtime.sqlite"),
            "CREATE TABLE runtime_rows (id TEXT PRIMARY KEY)",
        );
        let objects = state.join("blobs").join("objects");
        std::fs::create_dir_all(&objects).unwrap();
        std::fs::write(objects.join(format!("{}.bin", "a".repeat(64))), b"x").unwrap();
        std::fs::write(state.join(GATEWAY_PEER_KEY_FILE), [0u8; 32]).unwrap();
        std::fs::write(state.join(RUNTIME_REGISTRY_FILE), b"{}").unwrap();

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
        assert_eq!(diagnosis.inventory.len(), 1);
        assert_eq!(diagnosis.inventory[0].databases.len(), 2);
        let found = codes(&diagnosis);
        for expected in [
            FINDING_NO_SCHEMA_LEDGER,
            FINDING_BLOB_ROOT,
            FINDING_PEER_KEY_FILE,
            FINDING_RUNTIME_REGISTRY,
            FINDING_DURABILITY_CENSUS_UNAVAILABLE,
        ] {
            assert!(found.contains(&expected), "missing {expected}: {found:?}");
        }
        assert!(!found.contains(&FINDING_FILE_NAME_TWINS));
    }

    #[tokio::test]
    async fn file_name_twins_detected_for_databases_and_memory_roots() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        create_db_with_table(&state.join("sessions.db"), "CREATE TABLE s (id TEXT)");
        create_db_with_table(&state.join("sessions.sqlite"), "CREATE TABLE s (id TEXT)");
        create_db_with_table(&state.join("continuity.db"), CONTINUITY_DDL);
        create_db_with_table(&state.join("identity_continuity.sqlite"), CONTINUITY_DDL);
        std::fs::create_dir_all(state.join("agent-memory")).unwrap();
        std::fs::create_dir_all(state.join("agent-memory-sqlite")).unwrap();

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        let twins: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_FILE_NAME_TWINS)
            .collect();
        assert_eq!(twins.len(), 3, "{diagnosis:?}");
        assert!(twins.iter().all(|f| f.severity == FindingSeverity::Error));
        assert!(twins.iter().any(|f| f.message.contains("sessions")));
        assert!(twins.iter().any(|f| f.message.contains("continuity")));
        assert!(twins.iter().any(|f| f.message.contains("agent-memory")));
        // Every twin is still inventoried individually.
        assert_eq!(diagnosis.inventory[0].databases.len(), 4);
    }

    #[tokio::test]
    async fn legacy_spelling_alone_is_not_a_twin() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        create_db_with_table(&state.join("sessions.sqlite"), "CREATE TABLE s (id TEXT)");
        create_db_with_table(&state.join("continuity.db"), CONTINUITY_DDL);

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        assert!(!codes(&diagnosis).contains(&FINDING_FILE_NAME_TWINS));
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
        assert_eq!(diagnosis.inventory[0].databases.len(), 2);
    }

    /// The doctor's inventory holds the realm files of each mob a launch
    /// hosts beside its launch mob, with their ledger versions, and its
    /// artifact sweep finds what lies beside them.
    ///
    /// A memory root with the launch mob's realm file and one hosted mob's,
    /// both made through the bundled store (so each carries its ledger and
    /// the lock file its operations leave), and a quarantined realm file in
    /// the hosted mob's directory. The inventory names both realm files,
    /// the hosted mob's at the version the launch mob's is at; the lock
    /// file and the quarantined file beside the hosted mob's realm file are
    /// findings, as those in the root are. A file directly in the hosted
    /// directory is in no store and is not inventoried.
    #[tokio::test]
    async fn the_inventory_holds_the_realm_files_of_a_mob_hosted_beside_the_launch_mob() {
        use crate::memory::sqlite_store::SqliteAgentMemoryStore;
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let root = state.join("agent-memory");
        let second = root.join("hosted-mobs.d").join("second");
        for (dir, realm) in [(&root, "alpha"), (&second, "mob.second")] {
            let store = SqliteAgentMemoryStore::open(dir).unwrap();
            store.open_realm_ledgered(realm).unwrap();
        }
        let of_the_launch_mob = root.join("alpha.sqlite3");
        let of_the_second = second.join("mob%2Esecond.sqlite3");
        assert!(of_the_launch_mob.is_file() && of_the_second.is_file());
        // An operation of a store leaves its lock file beside the database.
        drop(meerkat_sqlite::OperationGuard::for_database(&of_the_second).unwrap());
        let quarantined = second.join("mob%2Esecond.sqlite3.corrupt-42");
        std::fs::write(&quarantined, b"quarantined").unwrap();
        drop(Connection::open(root.join("hosted-mobs.d").join("stray.sqlite3")).unwrap());

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
        let databases = &diagnosis.inventory[0].databases;
        let version_of = |path: &Path| {
            databases
                .iter()
                .find(|database| database.path == path)
                .and_then(|database| {
                    database
                        .domains
                        .iter()
                        .find(|(domain, _)| domain == MEMORY_LEDGER_DOMAIN)
                        .and_then(|(_, version)| *version)
                })
        };
        assert!(
            version_of(&of_the_launch_mob).is_some(),
            "the launch mob's realm file is inventoried, as before"
        );
        assert_eq!(
            version_of(&of_the_second),
            version_of(&of_the_launch_mob),
            "the hosted mob's realm file is inventoried, at the same ledger version: {:?}",
            databases
                .iter()
                .map(|database| &database.path)
                .collect::<Vec<_>>()
        );
        assert!(
            databases
                .iter()
                .all(|database| !database.path.ends_with("stray.sqlite3")),
            "a file directly in the hosted directory is in no store"
        );
        let found_beside_the_second: Vec<&Path> = diagnosis
            .findings
            .iter()
            .filter_map(|finding| finding.path.as_deref())
            .filter(|path| path.parent() == Some(second.as_path()))
            .collect();
        assert!(
            found_beside_the_second.contains(&quarantined.as_path()),
            "the quarantined file beside the hosted mob's realm file is a finding: \
             {found_beside_the_second:?}"
        );
        assert!(
            found_beside_the_second
                .iter()
                .any(|path| path.to_string_lossy().ends_with(".mfence")),
            "and so is the lock file its operations left: {found_beside_the_second:?}"
        );
    }

    /// A diagnosis leaves out the mob stores it is told to, with what lies
    /// beside them, and its censuses read the stores it holds. A state
    /// directory holds, under `mobs/`, the realm's profile database and the
    /// stores of two mobs, each with the lock file an operation leaves, and
    /// a memory root with the launch mob's realm file and one mob's own
    /// directory. Told to show the third mob's store alone, the diagnosis
    /// has no path of the second mob's store, of its lock file or of its
    /// memory directory, and its census of the mobs a host created reads
    /// one store; the third mob's store with its lock file, the realm's
    /// database and the launch mob's realm file
    /// stay. Told to leave every mob's store out, it has neither mob's and
    /// reads none, and still has the realm's database with its lock file.
    /// Told nothing, it has all of them.
    #[test]
    fn a_diagnosis_leaves_out_the_mob_stores_it_is_told_to_and_reads_the_rest() {
        use crate::memory::sqlite_store::SqliteAgentMemoryStore;
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let mobs = crate::child_mob_storage::child_mob_root(state);
        std::fs::create_dir_all(&mobs).unwrap();
        let profiles = crate::child_mob_storage::REALM_PROFILE_DATABASE;
        for database in ["mob--second.db", "mob--third.db", profiles] {
            let database = mobs.join(database);
            drop(Connection::open(&database).unwrap());
            drop(meerkat_sqlite::OperationGuard::for_database(&database).unwrap());
        }
        let root = state.join("agent-memory");
        for (dir, realm) in [
            (root.clone(), "alpha"),
            (root.join(HOSTED_MOBS_DIR).join("second"), "beta"),
        ] {
            SqliteAgentMemoryStore::open(&dir)
                .unwrap()
                .open_realm_ledgered(realm)
                .unwrap();
        }

        // Every path the diagnosis holds, and the stores its census of the
        // mobs a host created has a finding for.
        let read = |left_out: MobStoresLeftOut| {
            let diagnosis = diagnose_blocking_leaving_out(
                &scope(&[state]),
                None,
                DoctorOptions::default(),
                &left_out,
            );
            let mut paths: Vec<String> = diagnosis
                .findings
                .iter()
                .filter_map(|finding| finding.path.as_deref())
                .chain(
                    diagnosis
                        .inventory
                        .iter()
                        .flat_map(|entry| entry.databases.iter())
                        .map(|database| database.path.as_path()),
                )
                .map(|path| path.to_string_lossy().into_owned())
                .collect();
            paths.sort();
            paths.dedup();
            let census: Vec<String> = diagnosis
                .findings
                .iter()
                .filter(|finding| finding.code == FINDING_HOST_CREATED_MOBS)
                .filter_map(|finding| finding.path.as_deref())
                .filter(|path| *path != state)
                .filter_map(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .collect();
            (paths, census)
        };
        let holds = |paths: &[String], part: &str| paths.iter().any(|path| path.contains(part));
        let of_the_second_mob = ["mob--second.db", "hosted-mobs.d"];
        let of_the_others = [
            "mob--third.db",
            "mob--third.db.mfence",
            "realm_profiles.db",
            "realm_profiles.db.mfence",
            "alpha.sqlite3",
        ];

        let (paths, census) = read(MobStoresLeftOut::none());
        for part in of_the_second_mob.iter().chain(&of_the_others) {
            assert!(
                holds(&paths, part),
                "the whole diagnosis holds {part}: {paths:?}"
            );
        }
        assert!(holds(&paths, "mob--second.db.mfence"), "{paths:?}");
        assert_eq!(census, ["mob--second.db", "mob--third.db"]);

        let (paths, census) = read(MobStoresLeftOut::showing_only(
            [(OsString::from("mob--third.db"), None)],
            std::iter::empty(),
        ));
        for part in of_the_second_mob {
            assert!(
                !holds(&paths, part),
                "a mob that is left out is on no path, {part} neither: {paths:?}"
            );
        }
        for part in of_the_others {
            assert!(holds(&paths, part), "{part} stays: {paths:?}");
        }
        assert_eq!(
            census,
            ["mob--third.db"],
            "the census reads the store it holds"
        );

        let (paths, census) = read(MobStoresLeftOut::every());
        for part in ["mob--", "hosted-mobs.d"] {
            assert!(
                !holds(&paths, part),
                "with every mob's store left out, {part} is on no path: {paths:?}"
            );
        }
        for part in [
            "realm_profiles.db",
            "realm_profiles.db.mfence",
            "alpha.sqlite3",
        ] {
            assert!(holds(&paths, part), "{part} stays: {paths:?}");
        }
        assert!(census.is_empty(), "the census reads no store: {census:?}");
    }

    /// Told which mobs' stores and memory to show, a diagnosis shows those
    /// alone, and a file beside a store or a memory database by the time in
    /// its name. A state directory
    /// holds, under `mobs/`, the realm's profile database with its lock
    /// file and the stores of three mobs. Beside each store lie its lock
    /// file, its presence lock file, and a backup, a backup with a purpose
    /// in its name and a quarantined copy, each named with the second
    /// before a given moment and with the second of that moment. The
    /// diagnosis is told that the first mob stands since
    /// that moment, that the second stands and its creation did not read,
    /// and nothing of the third. Beside the first store it shows the two
    /// lock files and the two backups and the quarantined copy that are
    /// not older than the mob; beside the second the two lock files alone;
    /// beside the third nothing, and not the third store itself. The
    /// realm's database with its lock file is shown. A memory root holds
    /// the directory of the first mob and of the third, each with a realm
    /// database and a backup of either second beside it: the diagnosis
    /// shows the first mob's database, the lock file its operations left
    /// and the backup that is not older than the mob, and nothing of the
    /// third's directory. Told to leave nothing
    /// out, it shows every file.
    #[test]
    fn a_diagnosis_shows_a_file_beside_a_mob_store_by_the_mob_that_stands_under_its_id() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let mobs = crate::child_mob_storage::child_mob_root(state);
        std::fs::create_dir_all(&mobs).unwrap();
        let profiles = crate::child_mob_storage::REALM_PROFILE_DATABASE;
        let stores = ["mob--first.db", "mob--second.db", "mob--third.db"];
        for database in stores.iter().copied().chain([profiles]) {
            let database = mobs.join(database);
            drop(Connection::open(&database).unwrap());
            drop(meerkat_sqlite::OperationGuard::for_database(&database).unwrap());
        }
        // The moment the first mob stands since, in seconds of the clock,
        // and the second before it.
        let at: u64 = 1_700_000_100;
        let before = at - 1;
        let beside = |store: &str| {
            [
                format!("{store}.mfence"),
                format!("{store}.mpresence"),
                format!("{store}.pre-0.9.17-{before}"),
                format!("{store}.pre-0.9.17-{at}"),
                format!("{store}.pre-0.9.17-{before}.wal"),
                format!("{store}.pre-0.9.17-{at}.wal"),
                format!("{store}.corrupt-{before}"),
                format!("{store}.corrupt-{at}"),
            ]
        };
        for store in stores {
            for name in beside(store) {
                if !mobs.join(&name).exists() {
                    std::fs::write(mobs.join(&name), b"").unwrap();
                }
            }
        }

        // The memory of the first mob and of the third, each in its own
        // directory below the memory root's directory of the hosted mobs.
        let hosted = state.join("agent-memory").join(HOSTED_MOBS_DIR);
        for (segment, realm) in [("first", "alpha"), ("third", "beta")] {
            let dir = hosted.join(segment);
            crate::memory::sqlite_store::SqliteAgentMemoryStore::open(&dir)
                .unwrap()
                .open_realm_ledgered(realm)
                .unwrap();
            // An operation of a store leaves its lock file beside the database.
            drop(
                meerkat_sqlite::OperationGuard::for_database(&dir.join(format!("{realm}.sqlite3")))
                    .unwrap(),
            );
            for second in [before, at] {
                std::fs::write(
                    dir.join(format!("{realm}.sqlite3.pre-0.9.17-{second}")),
                    b"",
                )
                .unwrap();
            }
        }

        // The names of the files under `mobs/` a diagnosis holds a path of,
        // and, as `<directory>/<file>`, of the files in a hosted mob's
        // memory directory.
        let shown = |left_out: MobStoresLeftOut| -> (BTreeSet<String>, BTreeSet<String>) {
            let diagnosis = diagnose_blocking_leaving_out(
                &scope(&[state]),
                None,
                DoctorOptions::default(),
                &left_out,
            );
            let paths: Vec<&Path> = diagnosis
                .findings
                .iter()
                .filter_map(|finding| finding.path.as_deref())
                .chain(
                    diagnosis
                        .inventory
                        .iter()
                        .flat_map(|entry| entry.databases.iter())
                        .map(|database| database.path.as_path()),
                )
                .collect();
            let name_of = |path: &Path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            };
            (
                paths
                    .iter()
                    .filter(|path| path.parent() == Some(mobs.as_path()))
                    .filter_map(|path| name_of(path))
                    .collect(),
                paths
                    .iter()
                    .filter(|path| path.parent().and_then(Path::parent) == Some(hosted.as_path()))
                    .filter_map(|path| {
                        Some(format!("{}/{}", name_of(path.parent()?)?, name_of(path)?))
                    })
                    .collect(),
            )
        };
        let names = |names: &[String]| names.iter().cloned().collect::<BTreeSet<String>>();
        let of_the_stores_and_the_realm: Vec<String> = stores
            .iter()
            .copied()
            .chain([profiles])
            .map(str::to_string)
            .chain([format!("{profiles}.mfence")])
            .collect();

        let mut every_file = of_the_stores_and_the_realm;
        for store in stores {
            every_file.extend(beside(store));
        }
        let (under_mobs, of_memory) = shown(MobStoresLeftOut::none());
        assert_eq!(
            under_mobs,
            names(&every_file),
            "told to leave nothing out, the diagnosis shows every file under mobs/"
        );
        for part in [
            "first/alpha.sqlite3".to_string(),
            format!("first/alpha.sqlite3.pre-0.9.17-{before}"),
            format!("first/alpha.sqlite3.pre-0.9.17-{at}"),
            "third/beta.sqlite3".to_string(),
            format!("third/beta.sqlite3.pre-0.9.17-{at}"),
        ] {
            assert!(
                of_memory.contains(&part),
                "told to leave nothing out, the diagnosis shows {part}: {of_memory:?}"
            );
        }

        let mut by_the_rule: Vec<String> = ["mob--first.db", "mob--second.db", profiles]
            .into_iter()
            .map(str::to_string)
            .chain([format!("{profiles}.mfence")])
            .collect();
        by_the_rule.extend([
            "mob--first.db.mfence".to_string(),
            "mob--first.db.mpresence".to_string(),
            format!("mob--first.db.pre-0.9.17-{at}"),
            format!("mob--first.db.pre-0.9.17-{at}.wal"),
            format!("mob--first.db.corrupt-{at}"),
            "mob--second.db.mfence".to_string(),
            "mob--second.db.mpresence".to_string(),
        ]);
        let (under_mobs, of_memory) = shown(MobStoresLeftOut::showing_only(
            [
                (OsString::from("mob--first.db"), Some(at * 1000)),
                (OsString::from("mob--second.db"), None),
            ],
            [(OsString::from("first"), Some(at * 1000))],
        ));
        assert_eq!(
            under_mobs,
            names(&by_the_rule),
            "a store is shown when it is named, and a file beside it by the time in its name"
        );
        for part in [
            "first/alpha.sqlite3".to_string(),
            format!("first/alpha.sqlite3.pre-0.9.17-{at}"),
        ] {
            assert!(
                of_memory.contains(&part),
                "the memory of a mob that is named is shown, {part} too: {of_memory:?}"
            );
        }
        assert!(
            of_memory
                .iter()
                .any(|part| part.starts_with("first/") && part.ends_with(".mfence")),
            "the lock file in the memory directory of a mob that is named is shown: {of_memory:?}"
        );
        assert!(
            !of_memory.contains(&format!("first/alpha.sqlite3.pre-0.9.17-{before}")),
            "a backup older than the mob is not shown beside its memory database: {of_memory:?}"
        );
        assert!(
            !of_memory.iter().any(|part| part.starts_with("third/")),
            "the memory of a mob that is not named is not shown: {of_memory:?}"
        );
    }

    #[tokio::test]
    async fn continuity_census_classifies_current_and_undecodable_payloads() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let db_path = state.join("continuity.db");
        create_db_with_table(&db_path, CONTINUITY_DDL);
        {
            let conn = Connection::open(&db_path).unwrap();
            let (sid_a, data_a) = unstamped_session_payload();
            insert_snapshot(&conn, &sid_a, "domain:security", &data_a);
            let (sid_b, data_b) = unstamped_session_payload();
            insert_snapshot(&conn, &sid_b, "domain:security", &data_b);
            insert_snapshot(&conn, "sid-garbage", "domain:ops", b"not-a-session");
        }

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        // Current-format documents census clean: no released-envelope
        // finding (the retired stamped/legacy census is gone with the
        // 0.8.11 vocabulary reset).
        assert!(
            !codes(&diagnosis).contains(&FINDING_RELEASED_0810_CONTINUITY_SNAPSHOTS),
            "{diagnosis:?}"
        );
        let undecodable = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_CONTINUITY_SNAPSHOT_UNDECODABLE)
            .expect("undecodable finding");
        assert!(undecodable.message.starts_with("1 snapshot"));

        // The realm filter narrows the census to one identity.
        let filtered = diagnose_state_dir(&scope(&[state]).with_realm("domain:ops")).await;
        assert!(codes(&filtered).contains(&FINDING_CONTINUITY_SNAPSHOT_UNDECODABLE));
    }

    /// M4b: a head-canonical continuity file censuses its head rows (with
    /// the same full materialization the blob path pays), reports the ledger at
    /// the head-canonical version, and reports the shadowed blob row as a
    /// frozen archive instead of censusing a document nothing serves.
    #[tokio::test]
    async fn continuity_census_is_representation_aware_for_head_canonical_sessions() {
        use crate::identity_first::{
            AgentIdentity, CheckpointVersion, ContinuityGeneration, ContinuityIncrementalSessions,
            ContinuityRecord, ContinuityStore, ContinuityWriteCursor, FencingToken,
            LocalContinuityStore, SessionSnapshot,
        };

        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let db_path = state.join("continuity.sqlite3");
        let identity = AgentIdentity::parse("domain:stamped").unwrap();
        let stamped = {
            let mut session = Session::new();
            session.push(Message::User(UserMessage::text("stamped")));
            session
        };
        let session_id = stamped.id().clone();
        // The archived blob is the pre-stamp precursor of the same session:
        // same id, same transcript, no checkpoint stamp.
        let legacy_blob = {
            let mut precursor = Session::with_id(session_id.clone());
            precursor.push(Message::User(UserMessage::text("stamped")));
            serde_json::to_vec(&precursor).unwrap()
        };

        {
            let store = LocalContinuityStore::open(&db_path).unwrap();
            store
                .upsert_continuity_record(
                    &ContinuityRecord {
                        identity: identity.clone(),
                        agent_runtime_id: crate::identity_first::AgentRuntimeId::parse(
                            "rt:domain:stamped",
                        )
                        .unwrap(),
                        session_id: session_id.clone(),
                        generation: ContinuityGeneration::new(1),
                        checkpoint_version: CheckpointVersion::new(0),
                    },
                    FencingToken::new(1),
                )
                .await
                .unwrap();
            // A pre-existing blob row for the same session becomes the frozen
            // archive once the head row lands.
            store
                .save_session_snapshot(
                    &identity,
                    &session_id,
                    ContinuityGeneration::new(1),
                    CheckpointVersion::new(1),
                    FencingToken::new(1),
                    &SessionSnapshot { data: legacy_blob },
                )
                .await
                .unwrap();

            // The first delta write migrates the blob to head+rows and
            // freezes the blob row as an archive.
            let cursor = |version: u64| ContinuityWriteCursor {
                identity: identity.clone(),
                generation: ContinuityGeneration::new(1),
                checkpoint_version: CheckpointVersion::new(version),
                fencing_token: FencingToken::new(1),
            };
            let head = store.load_head(&session_id).await.unwrap().unwrap();
            let migrated_token =
                meerkat_core::session_store::session_head_cas_token(&head).unwrap();
            store
                .save_head(
                    &cursor(2),
                    &head,
                    meerkat_core::session_store::SessionHeadCas::IfToken(migrated_token),
                )
                .await
                .unwrap();
            // A whole-document save of the STAMPED document now converts
            // into the head row (the archive stays frozen).
            store
                .save_session_snapshot(
                    &identity,
                    &session_id,
                    ContinuityGeneration::new(1),
                    CheckpointVersion::new(3),
                    FencingToken::new(1),
                    &SessionSnapshot {
                        data: serde_json::to_vec(&stamped).unwrap(),
                    },
                )
                .await
                .unwrap();
        }

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        assert!(
            !diagnosis.has_errors(),
            "a verified head-canonical session must census clean: {diagnosis:?}"
        );
        assert!(
            !codes(&diagnosis).contains(&FINDING_RELEASED_0810_CONTINUITY_SNAPSHOTS),
            "the shadowed archive must not be censused as a live released document: {diagnosis:?}"
        );
        let archived = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_CONTINUITY_ARCHIVED_SNAPSHOT)
            .expect("the frozen archive must be reported as inventory");
        assert_eq!(archived.severity, FindingSeverity::Info);
        assert_eq!(archived.realm.as_deref(), Some("domain:stamped"));

        let entry = &diagnosis.inventory[0];
        let continuity = entry
            .databases
            .iter()
            .find(|db| db.path.ends_with("continuity.sqlite3"))
            .expect("continuity inventory");
        assert_eq!(
            continuity.domains,
            vec![("meta-continuity".to_string(), Some(2))],
            "a file carrying head rows reports the head-canonical ledger version"
        );
    }

    #[tokio::test]
    async fn ledger_state_reported_with_and_without_ledger_table() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        create_db_with_table(&state.join("continuity.db"), CONTINUITY_DDL);
        create_db_with_table(
            &state.join("meta_metadata.sqlite3"),
            "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL);
             INSERT INTO meerkat_schema (domain, version) VALUES ('meta-metadata', 3);
             INSERT INTO meerkat_schema (domain, version) VALUES ('surprise-domain', 7);",
        );

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        assert!(codes(&diagnosis).contains(&FINDING_NO_SCHEMA_LEDGER));
        let entry = &diagnosis.inventory[0];
        let continuity = entry
            .databases
            .iter()
            .find(|db| db.path.ends_with("continuity.db"))
            .expect("continuity inventory");
        assert_eq!(
            continuity.domains,
            vec![("meta-continuity".to_string(), None)]
        );
        let metadata = entry
            .databases
            .iter()
            .find(|db| db.path.ends_with("meta_metadata.sqlite3"))
            .expect("metadata inventory");
        assert!(
            metadata
                .domains
                .contains(&("meta-metadata".to_string(), Some(3)))
        );
        assert!(
            metadata
                .domains
                .contains(&("surprise-domain".to_string(), Some(7)))
        );
    }

    #[tokio::test]
    async fn dangling_console_blob_reference_detected() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let missing = format!("sha256:{}", "a".repeat(64));
        let present = format!("sha256:{}", "b".repeat(64));
        let objects = state.join("blobs").join("objects");
        std::fs::create_dir_all(&objects).unwrap();
        std::fs::write(objects.join(format!("{}.bin", "b".repeat(64))), b"x").unwrap();
        let db_path = state.join("meta_console.sqlite3");
        create_db_with_table(&db_path, CONSOLE_DDL);
        {
            let conn = Connection::open(&db_path).unwrap();
            for (idx, blob_id) in [&missing, &present].into_iter().enumerate() {
                conn.execute(
                    "INSERT INTO console_frames (id, dedupe_key, payload_json) \
                     VALUES (?1, ?2, ?3)",
                    rusqlite::params![
                        format!("frame-{idx}"),
                        format!("dedupe-{idx}"),
                        serde_json::json!({ "blob_id": blob_id }).to_string(),
                    ],
                )
                .unwrap();
            }
        }

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        let dangling: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|f| f.code == FINDING_DANGLING_CONSOLE_BLOB_REFERENCE)
            .collect();
        assert_eq!(dangling.len(), 1, "{diagnosis:?}");
        assert!(dangling[0].message.contains(&missing));
        assert!(!dangling[0].message.contains(&present));
        assert!(diagnosis.has_errors());
    }

    #[tokio::test]
    async fn artifact_and_sidecar_findings_are_informational() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        create_db_with_table(
            &state.join(WORKGRAPH_ADMISSION_SIDECAR_FILE),
            "CREATE TABLE admission_lock (id INTEGER PRIMARY KEY)",
        );
        std::fs::write(state.join("sessions.db.mfence"), b"").unwrap();
        std::fs::write(state.join("sessions.db.mpresence"), b"").unwrap();
        std::fs::write(
            state.join(crate::storage_layout::STATE_DIR_LOCK_FILE_NAME),
            b"",
        )
        .unwrap();
        std::fs::write(state.join("sessions.db.pre-0.0.1-1700000000"), b"backup").unwrap();
        std::fs::write(state.join("continuity.db.corrupt-123"), b"x").unwrap();
        // Lookalikes outside the registered full shape are never reported
        // as maintenance artifacts.
        std::fs::write(state.join("notes.pre-release"), b"user file").unwrap();
        std::fs::write(state.join("report.corrupt-12a"), b"user file").unwrap();
        let legacy_shard = state.join("blobs").join("aa");
        std::fs::create_dir_all(&legacy_shard).unwrap();
        std::fs::write(legacy_shard.join(format!("{}.json", "a".repeat(64))), b"{}").unwrap();

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        let found = codes(&diagnosis);
        for expected in [
            FINDING_WORKGRAPH_ADMISSION_SIDECAR,
            FINDING_MAINTENANCE_FENCE_LOCK,
            FINDING_STATE_DIR_LOCK,
            FINDING_BACKUP_ARTIFACT,
            FINDING_QUARANTINE_ARTIFACT,
            FINDING_LEGACY_FS_BLOBS,
        ] {
            assert!(found.contains(&expected), "missing {expected}: {found:?}");
        }
        // Exactly the strictly-shaped artifacts are reported; the lookalike
        // user files are not.
        let count_of = |code: &str| found.iter().filter(|found| **found == code).count();
        assert_eq!(count_of(FINDING_BACKUP_ARTIFACT), 1, "{found:?}");
        assert_eq!(count_of(FINDING_QUARANTINE_ARTIFACT), 1, "{found:?}");
        // A fence lock's presence-lock sibling is inventoried as well.
        assert!(
            diagnosis.findings.iter().any(|finding| {
                finding.code == FINDING_MAINTENANCE_FENCE_LOCK
                    && finding.message.starts_with("presence lock file")
                    && finding
                        .path
                        .as_deref()
                        .is_some_and(|path| path.ends_with("sessions.db.mpresence"))
            }),
            "{diagnosis:?}"
        );
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
    }

    #[tokio::test]
    async fn live_durability_census_attaches_resolved_summary() {
        let temp = tempfile::tempdir().unwrap();
        let summary = ResolvedStorageSummary::new(BlobDurability::PersistentDisk, Some(true));
        let diagnosis =
            diagnose_state_dir_with_runtime(&scope(&[temp.path()]), Some(summary)).await;
        let found = codes(&diagnosis);
        assert!(found.contains(&FINDING_BLOB_DURABILITY));
        assert!(found.contains(&FINDING_SESSION_STORE_INCREMENTAL));
        assert!(!found.contains(&FINDING_DURABILITY_CENSUS_UNAVAILABLE));
        let blob = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_BLOB_DURABILITY)
            .expect("blob durability finding");
        assert!(blob.message.contains("persistent_disk"));
    }

    #[tokio::test]
    async fn explicit_roots_are_the_only_thing_read_and_missing_roots_reported() {
        let temp = tempfile::tempdir().unwrap();
        let scoped = temp.path().join("scoped");
        let unscoped = temp.path().join("unscoped");
        std::fs::create_dir_all(&scoped).unwrap();
        std::fs::create_dir_all(&unscoped).unwrap();
        create_db_with_table(&scoped.join("sessions.db"), "CREATE TABLE s (id TEXT)");
        create_db_with_table(&unscoped.join("sessions.db"), "CREATE TABLE s (id TEXT)");

        let diagnosis = diagnose_state_dir(&scope(&[&scoped])).await;
        assert_eq!(diagnosis.inventory.len(), 1);
        assert_eq!(diagnosis.inventory[0].root, scoped);

        let missing = temp.path().join("nope");
        let diagnosis = diagnose_state_dir(&scope(&[&missing])).await;
        assert!(codes(&diagnosis).contains(&FINDING_STATE_ROOT_MISSING));
        assert!(diagnosis.inventory.is_empty());
    }

    #[tokio::test]
    async fn empty_shell_databases_are_flagged() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        // A zero-table database file.
        drop(Connection::open(state.join("schedule.sqlite")).unwrap());

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        let shell = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_EMPTY_DATABASE_SHELL)
            .expect("empty shell finding");
        assert_eq!(shell.severity, FindingSeverity::Info);
        assert!(
            shell
                .path
                .as_ref()
                .is_some_and(|p| p.ends_with("schedule.sqlite"))
        );
    }

    #[tokio::test]
    async fn storage_migrator_delegates() {
        let temp = tempfile::tempdir().unwrap();
        create_db_with_table(&temp.path().join("sessions.db"), "CREATE TABLE s (id TEXT)");
        let migrator = MetaStorageMigrator;
        let diagnosis = migrator
            .diagnose(&scope(&[temp.path()]))
            .await
            .expect("diagnose never fails on disk");
        assert_eq!(diagnosis.inventory.len(), 1);
    }

    fn metadata_object(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        value.as_object().expect("metadata object").clone()
    }

    #[test]
    fn compat_classification_follows_the_review_rules() {
        use serde_json::json;

        let classify = |metadata: serde_json::Value| {
            let metadata = metadata_object(metadata);
            let stamp = classify_stamp_schema(&metadata);
            let witness = classify_witness_format(&metadata, &stamp);
            (stamp, witness)
        };

        // Unstamped, no carrier: witness defaults to 2.
        let (stamp, witness) = classify(json!({}));
        assert_eq!(stamp, StampSchemaEvidence::Absent);
        assert_eq!(witness, WitnessFormatEvidence::Format(2));

        // Stamp schema 2, no carrier: implied witness 2.
        let (stamp, witness) = classify(json!({
            RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": 2}
        }));
        assert_eq!(stamp, StampSchemaEvidence::Version(2));
        assert_eq!(witness, WitnessFormatEvidence::Format(2));

        // Stamp schema 3, no carrier: implied witness 3.
        let (stamp, witness) = classify(json!({
            RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": 3}
        }));
        assert_eq!(stamp, StampSchemaEvidence::Version(3));
        assert_eq!(witness, WitnessFormatEvidence::Format(3));

        // A bare-string carrier is witness 2 even beside a schema-3 stamp:
        // the carrier IS the witness evidence, and the implied-format
        // fallback never overrides it.
        let (stamp, witness) = classify(json!({
            RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": 3},
            RELEASED_TRANSCRIPT_HISTORY_WITNESS_KEY: "sha256:abc"
        }));
        assert_eq!(stamp, StampSchemaEvidence::Version(3));
        assert_eq!(witness, WitnessFormatEvidence::Format(2));

        // An object carrier declares its own witness_format.
        let (stamp, witness) = classify(json!({
            RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": 2},
            RELEASED_TRANSCRIPT_HISTORY_WITNESS_KEY: {
                "witness_format": 3,
                "revision_digest_format": 2,
                "digest": "sha256:abc"
            }
        }));
        assert_eq!(stamp, StampSchemaEvidence::Version(2));
        assert_eq!(witness, WitnessFormatEvidence::Format(3));

        // Malformed evidence is never laundered into a format number.
        let (_, witness) = classify(json!({
            RELEASED_TRANSCRIPT_HISTORY_WITNESS_KEY: {"digest": "sha256:abc"}
        }));
        assert!(matches!(witness, WitnessFormatEvidence::Malformed(_)));
        assert_eq!(witness.census_key(), MALFORMED_CENSUS_KEY);
        let (stamp, _) = classify(json!({
            RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": "three"}
        }));
        assert!(matches!(stamp, StampSchemaEvidence::Malformed(_)));
        assert_eq!(stamp.census_key(), MALFORMED_CENSUS_KEY);
        let (_, witness) = classify(json!({
            RELEASED_TRANSCRIPT_HISTORY_WITNESS_KEY: 7
        }));
        assert!(matches!(witness, WitnessFormatEvidence::Malformed(_)));
        assert_eq!(witness.census_key(), MALFORMED_CENSUS_KEY);
    }

    const SESSIONS_STORE_DDL: &str = "CREATE TABLE sessions (
        session_id    TEXT PRIMARY KEY,
        metadata_json TEXT NOT NULL,
        session_json  BLOB NOT NULL
    );
    CREATE TABLE session_heads (
        session_id    TEXT PRIMARY KEY,
        metadata_json TEXT NOT NULL
    )";

    fn insert_session_blob(conn: &Connection, session_id: &str, metadata_json: &str) {
        conn.execute(
            "INSERT INTO sessions (session_id, metadata_json, session_json) VALUES (?1, ?2, X'7B7D')",
            rusqlite::params![session_id, metadata_json],
        )
        .unwrap();
    }

    fn insert_session_head(conn: &Connection, session_id: &str, metadata_json: &str) {
        conn.execute(
            "INSERT INTO session_heads (session_id, metadata_json) VALUES (?1, ?2)",
            rusqlite::params![session_id, metadata_json],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn compat_census_covers_the_sessions_store_and_verbose_rows() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let db_path = state.join("sessions.db");
        create_db_with_table(&db_path, SESSIONS_STORE_DDL);
        {
            let conn = Connection::open(&db_path).unwrap();
            // Whole-blob, unstamped legacy.
            insert_session_blob(&conn, "s-legacy", "{}");
            // Whole-blob, schema-3 stamp (implied witness 3).
            insert_session_blob(
                &conn,
                "s-v3",
                &serde_json::json!({
                    RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": 3}
                })
                .to_string(),
            );
            // Whole-blob, unparseable metadata: censuses as format-unknown.
            insert_session_blob(&conn, "s-bad", "not json");
            // Head-canonical, schema-2 stamp + bare-string carrier.
            insert_session_head(
                &conn,
                "s-head",
                &serde_json::json!({
                    RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": 2},
                    RELEASED_TRANSCRIPT_HISTORY_WITNESS_KEY: "sha256:abc"
                })
                .to_string(),
            );
            // The shadowed blob twin of the head row is a frozen archive and
            // must not census.
            insert_session_blob(&conn, "s-head", "{}");
            // Head-canonical, object carrier declaring witness 3.
            insert_session_head(
                &conn,
                "s-head-v3",
                &serde_json::json!({
                    RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": 3},
                    RELEASED_TRANSCRIPT_HISTORY_WITNESS_KEY: {
                        "witness_format": 3,
                        "revision_digest_format": 2,
                        "digest": "sha256:def"
                    }
                })
                .to_string(),
            );
        }

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        let census = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_CENSUS)
            .expect("compat census finding");
        // Warning here is earned by the one document whose metadata does not
        // parse — never by a document being written in the current format.
        assert_eq!(census.severity, FindingSeverity::Warning, "{census:?}");
        for fragment in [
            "sessions store",
            "5 session(s)",
            "2 head-canonical",
            "3 whole-blob",
            "unstamped: 1",
            "2: 1",
            "3: 2",
            "1 document(s) censused as format-unknown",
        ] {
            assert!(
                census.message.contains(fragment),
                "missing '{fragment}' in: {}",
                census.message
            );
        }
        assert!(
            !census.message.contains("0.8.9") && !census.message.contains("readable"),
            "the census states what the store contains, never which binary can open it: {}",
            census.message
        );
        let unreadable = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_SESSION_UNREADABLE)
            .expect("unreadable finding");
        assert_eq!(unreadable.severity, FindingSeverity::Warning);
        assert!(
            unreadable.message.contains("s-bad"),
            "{}",
            unreadable.message
        );
        assert!(
            unreadable.message.contains("does not parse"),
            "the error string is the reportable fact: {}",
            unreadable.message
        );
        // Verbose rows are opt-in.
        assert!(
            !codes(&diagnosis).contains(&FINDING_STORAGE_COMPAT_SESSION),
            "{diagnosis:?}"
        );

        let verbose = diagnose_state_dir_blocking_with_options(
            &scope(&[state]),
            None,
            DoctorOptions { verbose: true },
        );
        let rows: Vec<_> = verbose
            .findings
            .iter()
            .filter(|f| f.code == FINDING_STORAGE_COMPAT_SESSION)
            .collect();
        assert_eq!(rows.len(), 4, "{rows:#?}");
        let head_v3 = rows
            .iter()
            .find(|f| f.message.contains("'s-head-v3'"))
            .expect("s-head-v3 row");
        for fragment in [
            "head-canonical representation",
            "checkpoint-stamp schema 3",
            "witness format 3",
        ] {
            assert!(
                head_v3.message.contains(fragment),
                "missing '{fragment}' in: {}",
                head_v3.message
            );
        }
        assert!(
            !head_v3.message.contains("0.8.9"),
            "a verbose row states the document's format, not a readability verdict: {}",
            head_v3.message
        );
        assert!(
            rows.iter().all(|f| !f.message.contains("'s-bad'")),
            "unreadable documents are reported through their own finding: {rows:#?}"
        );
    }

    const CONTINUITY_HEADS_DDL: &str = "CREATE TABLE continuity_session_heads (
        session_id TEXT PRIMARY KEY,
        identity   TEXT NOT NULL,
        head_json  BLOB NOT NULL
    )";

    #[tokio::test]
    async fn compat_census_covers_continuity_and_honors_the_identity_filter() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let db_path = state.join("continuity.db");
        create_db_with_table(&db_path, CONTINUITY_DDL);
        create_db_with_table(&db_path, CONTINUITY_HEADS_DDL);
        {
            let conn = Connection::open(&db_path).unwrap();
            // Whole-blob unstamped snapshot for identity a.
            let (sid_a, data_a) = unstamped_session_payload();
            insert_snapshot(&conn, &sid_a, "domain:a", &data_a);
            // Unreadable snapshot for identity a.
            insert_snapshot(&conn, "sid-garbage", "domain:a", b"not json");
            // Head-canonical schema-3 head for identity b, plus its frozen
            // blob archive (excluded from the census).
            let head_json = serde_json::json!({
                "metadata": {
                    RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": 3}
                }
            });
            conn.execute(
                "INSERT INTO continuity_session_heads (session_id, identity, head_json) \
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    "sid-head",
                    "domain:b",
                    serde_json::to_vec(&head_json).unwrap()
                ],
            )
            .unwrap();
            insert_snapshot(&conn, "sid-head", "domain:b", b"{}");
        }

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        let census = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_CENSUS)
            .expect("compat census finding");
        assert_eq!(census.severity, FindingSeverity::Warning);
        for fragment in [
            "continuity store",
            "3 session(s)",
            "1 head-canonical",
            "2 whole-blob",
            "unstamped: 1",
            "3: 1",
            "1 document(s) censused as format-unknown",
        ] {
            assert!(
                census.message.contains(fragment),
                "missing '{fragment}' in: {}",
                census.message
            );
        }
        let unreadable = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_SESSION_UNREADABLE)
            .expect("unreadable finding");
        assert_eq!(unreadable.realm.as_deref(), Some("domain:a"));

        // The identity filter narrows the census to one identity.
        let filtered = diagnose_state_dir(&scope(&[state]).with_realm("domain:b")).await;
        let census = filtered
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_CENSUS)
            .expect("filtered compat census");
        assert!(
            census.message.contains("1 session(s)"),
            "{}",
            census.message
        );
        assert!(
            !codes(&filtered).contains(&FINDING_STORAGE_COMPAT_SESSION_UNREADABLE),
            "{filtered:?}"
        );

        // Verbose continuity rows carry the identity as the finding realm.
        let verbose = diagnose_state_dir_blocking_with_options(
            &scope(&[state]),
            None,
            DoctorOptions { verbose: true },
        );
        let head_row = verbose
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_SESSION && f.message.contains("'sid-head'"))
            .expect("sid-head verbose row");
        assert_eq!(head_row.realm.as_deref(), Some("domain:b"));
        assert!(
            head_row.message.contains("head-canonical representation"),
            "{}",
            head_row.message
        );
    }

    /// Pinned meerkat runtime-store snapshot schema (the marker-stamp
    /// walker's fixture spelling).
    const RUNTIME_SNAPSHOTS_DDL: &str = "CREATE TABLE runtime_session_snapshots (
        runtime_id TEXT PRIMARY KEY,
        session_snapshot BLOB NOT NULL
    )";

    fn insert_runtime_snapshot(conn: &Connection, runtime_id: &str, data: &[u8]) {
        conn.execute(
            "INSERT INTO runtime_session_snapshots (runtime_id, session_snapshot) \
             VALUES (?1, ?2)",
            rusqlite::params![runtime_id, data],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn compat_census_covers_the_runtime_store() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let db_path = state.join("runtime.sqlite");
        create_db_with_table(&db_path, RUNTIME_SNAPSHOTS_DDL);
        {
            let conn = Connection::open(&db_path).unwrap();
            // Unstamped legacy session document.
            let (sid_legacy, data_legacy) = unstamped_session_payload();
            insert_runtime_snapshot(
                &conn,
                &format!("session-runtime:{sid_legacy}"),
                &data_legacy,
            );
            // Schema-3 stamp (implied witness 3): a retained witness-v3
            // snapshot on the authoritative resume path.
            insert_runtime_snapshot(
                &conn,
                "session-runtime:v3",
                &serde_json::to_vec(&serde_json::json!({
                    "metadata": {
                        RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": 3}
                    }
                }))
                .unwrap(),
            );
            // Malformed stamp evidence: never laundered into a version.
            insert_runtime_snapshot(
                &conn,
                "session-runtime:malformed",
                &serde_json::to_vec(&serde_json::json!({
                    "metadata": {
                        RELEASED_CHECKPOINT_STAMP_KEY: {"schema_version": "three"}
                    }
                }))
                .unwrap(),
            );
            // A payload that refuses even the minimal parse.
            insert_runtime_snapshot(&conn, "session-runtime:garbage", b"not json");
        }

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        let census = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_CENSUS)
            .expect("runtime compat census finding");
        assert_eq!(census.severity, FindingSeverity::Warning, "{census:?}");
        for fragment in [
            "runtime store",
            "4 session(s)",
            "0 head-canonical",
            "4 whole-blob",
            "unstamped: 1",
            "3: 1",
            "malformed: 1",
            "1 document(s) censused as format-unknown",
        ] {
            assert!(
                census.message.contains(fragment),
                "missing '{fragment}' in: {}",
                census.message
            );
        }
        let unreadable = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_SESSION_UNREADABLE)
            .expect("unreadable finding");
        assert!(
            unreadable.message.contains("session-runtime:garbage"),
            "{}",
            unreadable.message
        );

        // Verbose rows carry the runtime-id key and the store label.
        let verbose = diagnose_state_dir_blocking_with_options(
            &scope(&[state]),
            None,
            DoctorOptions { verbose: true },
        );
        let v3_row = verbose
            .findings
            .iter()
            .find(|f| {
                f.code == FINDING_STORAGE_COMPAT_SESSION
                    && f.message.contains("'session-runtime:v3'")
            })
            .expect("v3 runtime verbose row");
        for fragment in [
            "runtime store",
            "whole-blob representation",
            "checkpoint-stamp schema 3",
            "witness format 3",
        ] {
            assert!(
                v3_row.message.contains(fragment),
                "missing '{fragment}' in: {}",
                v3_row.message
            );
        }
    }

    #[tokio::test]
    async fn runtime_compat_census_tolerates_empty_and_absent_snapshot_stores() {
        let temp = tempfile::tempdir().unwrap();
        let empty = temp.path().join("empty");
        let tableless = temp.path().join("tableless");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&tableless).unwrap();
        create_db_with_table(&empty.join("runtime.sqlite"), RUNTIME_SNAPSHOTS_DDL);
        create_db_with_table(
            &tableless.join("runtime.sqlite"),
            "CREATE TABLE runtime_rows (id TEXT PRIMARY KEY)",
        );

        // An empty snapshot table censuses zero sessions at info severity.
        let diagnosis = diagnose_state_dir(&scope(&[&empty])).await;
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
        let census = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_CENSUS)
            .expect("empty runtime census");
        assert_eq!(census.severity, FindingSeverity::Info);
        assert!(
            census.message.contains("runtime store") && census.message.contains("0 session(s)"),
            "{}",
            census.message
        );

        // A runtime database without the snapshot table has nothing to say.
        let diagnosis = diagnose_state_dir(&scope(&[&tableless])).await;
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
        assert!(
            !codes(&diagnosis).contains(&FINDING_STORAGE_COMPAT_CENSUS),
            "{diagnosis:?}"
        );
    }

    #[tokio::test]
    async fn compat_census_skips_pre_evidence_sessions_schema() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        create_db_with_table(
            &state.join("sessions.db"),
            "CREATE TABLE sessions (session_id TEXT PRIMARY KEY)",
        );

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;
        assert!(!diagnosis.has_errors(), "{diagnosis:?}");
        let census = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_STORAGE_COMPAT_CENSUS)
            .expect("skip note");
        assert_eq!(census.severity, FindingSeverity::Info);
        assert!(census.message.contains("skipped"), "{}", census.message);
    }

    #[tokio::test]
    async fn recovery_hold_census_states_the_read_only_coverage() {
        let temp = tempfile::tempdir().unwrap();
        let diagnosis = diagnose_state_dir(&scope(&[temp.path()])).await;
        let hold = diagnosis
            .findings
            .iter()
            .find(|f| f.code == FINDING_RECOVERY_HOLD_CENSUS)
            .expect("recovery-hold coverage finding");
        assert_eq!(hold.severity, FindingSeverity::Info);
        assert!(
            hold.message.contains("persist no held-for-recovery"),
            "{}",
            hold.message
        );
        assert!(
            hold.message.contains("load-time verdicts"),
            "the census limit is stated, never probed: {}",
            hold.message
        );
    }

    #[tokio::test]
    async fn doctor_censuses_the_inherited_canonical_jobs_database() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp
            .path()
            .join(crate::storage_provider::DEFAULT_MEERKAT_LEVEL_REALM_ID)
            .join("jobs.sqlite3");
        let _store = meerkat::SqliteDetachedJobStore::open(path.clone()).unwrap();

        let diagnosis = diagnose_state_dir(&scope(&[temp.path()])).await;
        let jobs = diagnosis.inventory[0]
            .databases
            .iter()
            .find(|database| database.path == path)
            .expect("jobs database inventory");
        assert!(
            jobs.domains
                .iter()
                .any(|(domain, version)| domain == "jobs" && version.is_some())
        );
    }

    #[tokio::test]
    async fn first_boot_manifest_rows_are_listed_with_core_verdict() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let identity = crate::identity_first::AgentIdentity::parse("agent-a").unwrap();
        let session =
            meerkat_core::types::SessionId::parse("0192f0a0-0000-7000-8000-000000000001").unwrap();
        crate::identity_first::FirstBootManifest::write_new(
            state,
            vec![crate::identity_first::FirstBootRow::Resume {
                identity,
                session: session.clone(),
            }],
        )
        .unwrap();

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;

        let rows: Vec<_> = diagnosis
            .findings
            .iter()
            .filter(|finding| finding.code == FINDING_FIRST_BOOT_ROW_PENDING)
            .collect();
        assert_eq!(rows.len(), 1, "{:?}", diagnosis.findings);
        let row = rows[0];
        assert!(
            row.message.contains("resume row for identity agent-a"),
            "{}",
            row.message
        );
        assert!(
            row.message.contains(&session.to_string()),
            "{}",
            row.message
        );
        // No mob store in the directory: Core's verdict cannot be read.
        assert_eq!(row.severity, FindingSeverity::Warning, "{}", row.message);
        assert!(row.message.contains("unavailable"), "{}", row.message);
        assert!(!codes(&diagnosis).contains(&FINDING_FIRST_BOOT_MANIFEST_UNREADABLE));
    }

    #[tokio::test]
    async fn an_unreadable_first_boot_manifest_is_an_error() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let path = crate::identity_first::FirstBootManifest::path(state);
        std::fs::write(&path, b"{\"format\":\"something else\"}").unwrap();

        let diagnosis = diagnose_state_dir(&scope(&[state])).await;

        let finding = diagnosis
            .findings
            .iter()
            .find(|finding| finding.code == FINDING_FIRST_BOOT_MANIFEST_UNREADABLE)
            .unwrap_or_else(|| panic!("no unreadable-manifest finding: {:?}", diagnosis.findings));
        assert_eq!(finding.severity, FindingSeverity::Error);
        assert_eq!(finding.path.as_deref(), Some(path.as_path()));
        assert!(!codes(&diagnosis).contains(&FINDING_FIRST_BOOT_ROW_PENDING));
    }

    #[tokio::test]
    async fn a_state_dir_without_a_first_boot_manifest_reports_none() {
        let temp = tempfile::tempdir().unwrap();

        let diagnosis = diagnose_state_dir(&scope(&[temp.path()])).await;

        let codes = codes(&diagnosis);
        assert!(!codes.contains(&FINDING_FIRST_BOOT_MANIFEST_UNREADABLE));
        assert!(!codes.contains(&FINDING_FIRST_BOOT_ROW_PENDING));
    }

    /// The doctor lists each principal the Console accepted a token without
    /// `exp` for, by the principal and its flag only, reading the Console's
    /// session fence record without creating it.
    #[test]
    fn doctor_lists_console_principals_whose_tokens_never_expire() {
        let tmp = tempfile::tempdir().unwrap();
        let record = tmp
            .path()
            .join(crate::auth::session_fence::CONSOLE_SESSION_FENCES_FILE);
        let empty = diagnose_state_dir_blocking(&scope(&[tmp.path()]), None);
        assert!(!codes(&empty).contains(&FINDING_CONSOLE_NON_EXPIRING_PRINCIPAL));
        assert!(!record.exists(), "the doctor creates no record");

        let fences =
            crate::auth::session_fence::ConsoleSessionFences::open_in_state_dir(tmp.path())
                .unwrap();
        fences.note_non_expiring("svc:reporter");
        fences.note_non_expiring("carol@example.test");
        let diagnosis = diagnose_state_dir_blocking(&scope(&[tmp.path()]), None);
        let listed: Vec<&StorageFinding> = diagnosis
            .findings
            .iter()
            .filter(|finding| finding.code == FINDING_CONSOLE_NON_EXPIRING_PRINCIPAL)
            .collect();
        assert_eq!(listed.len(), 2, "{:#?}", diagnosis.findings);
        assert!(listed[0].message.contains("carol@example.test"));
        assert!(listed[1].message.contains("svc:reporter"));
        assert!(
            listed
                .iter()
                .all(|finding| finding.message.contains("non-expiring"))
        );

        std::fs::write(&record, "not a record").unwrap();
        let unreadable = diagnose_state_dir_blocking(&scope(&[tmp.path()]), None);
        assert!(codes(&unreadable).contains(&FINDING_CONSOLE_SESSION_RECORD_UNREADABLE));
    }

    // -----------------------------------------------------------------
    // Rollback census
    // -----------------------------------------------------------------

    fn census_envelope() -> u32 {
        meerkat_core::generated::session_persistence_version_authority::session_envelope_version_for_document(
            true,
        )
    }

    /// The session-bearing tables of a runtime store the envelope census
    /// reads, as Core's census reads them, without rows.
    fn create_census_runtime_tables(path: &Path) -> Connection {
        drop(meerkat_store::SqliteSessionStore::open(path).unwrap());
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE runtime_session_authority (
                 runtime_id TEXT PRIMARY KEY, session_id TEXT, boundary_head_json BLOB,
                 authority_version INTEGER, store_revision INTEGER, committed_head_token TEXT);
             CREATE TABLE runtime_whole_blob_authority (
                 runtime_id TEXT PRIMARY KEY, session_id TEXT, blob_sha256 TEXT);
             CREATE TABLE runtime_whole_blob_bodies (
                 blob_sha256 TEXT PRIMARY KEY, session_snapshot BLOB);
             CREATE TABLE runtime_whole_blob_provisional_tails (
                 runtime_id TEXT PRIMARY KEY, session_id TEXT, candidate_blob_sha256 TEXT);",
        )
        .unwrap();
        conn
    }

    fn insert_census_document(conn: &Connection, session: &str, count: usize, bytes: &[u8]) {
        conn.execute(
            "INSERT INTO sessions (session_id, created_at_ms, updated_at_ms, message_count, \
             total_tokens, metadata_json, session_json) VALUES (?1, 0, 0, ?2, 0, '{}', ?3)",
            rusqlite::params![session, count, bytes],
        )
        .unwrap();
    }

    fn insert_census_body(conn: &Connection, bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let digest = format!("row-sha256:{:x}", Sha256::digest(bytes));
        conn.execute(
            "INSERT INTO runtime_whole_blob_bodies (blob_sha256, session_snapshot) VALUES (?1, ?2)",
            rusqlite::params![digest, bytes],
        )
        .unwrap();
        digest
    }

    /// A runtime store with a session at the operator-instruction envelope in
    /// each source the census reads (a head row, a head-less document, a
    /// committed boundary head, a WholeBlob body, a provisional tail's
    /// candidate body: 5 sessions), and sessions it leaves out (a head row and
    /// a body at the envelope before, and a document at the envelope that a
    /// head row at the envelope before shadows).
    fn write_census_runtime_store(path: &Path) -> [String; 8] {
        use meerkat_core::session_store::PreparedHeadCanonicalMutation;
        use meerkat_store::sqlite_store::{
            HeadCanonicalMutationApplyOutcome, apply_prepared_head_canonical_mutation_in_txn,
            retain_runtime_boundary_head_metadata_in_txn,
        };

        // A pending target requires the instruction envelope but is not a transcript entry.
        let mark = |session: &mut Session| {
            session
                .set_session_instruction(meerkat_core::SessionInstructionWrite {
                    slot: meerkat_core::InstructionSlot {
                        namespace: meerkat_core::types::InstructionNamespace::new("app.example")
                            .unwrap(),
                        key: meerkat_core::types::InstructionKey::new("tone").unwrap(),
                    },
                    revision: meerkat_core::InstructionRevision::new(1).unwrap(),
                    change: meerkat_core::SessionInstructionChange::Activate {
                        body: "Answer formally.".to_owned(),
                        content_sha256: None,
                    },
                })
                .unwrap();
        };
        let instructed = || {
            let mut session = Session::new();
            mark(&mut session);
            session
        };
        let (head, before, mut shadowed) = (instructed(), Session::new(), Session::new());
        let (headless, boundary) = (instructed(), instructed());
        let (body, older_body, mut tail) = (instructed(), Session::new(), Session::new());
        let mut conn = create_census_runtime_tables(path);
        let tx = conn.transaction().unwrap();
        for session in [&head, &before, &shadowed, &boundary] {
            let root = PreparedHeadCanonicalMutation::prepare_root(session).unwrap();
            assert_eq!(
                apply_prepared_head_canonical_mutation_in_txn(&tx, &root).unwrap(),
                HeadCanonicalMutationApplyOutcome::Applied,
                "a root of a new session is installed"
            );
            if session.id() == boundary.id() {
                let head = root.successor_head();
                retain_runtime_boundary_head_metadata_in_txn(&tx, head).unwrap();
                let id = session.id().to_string();
                tx.execute(
                    "INSERT INTO runtime_session_authority (runtime_id, session_id, boundary_head_json, \
                     authority_version, store_revision, committed_head_token) VALUES (?1, ?2, ?3, 1, 1, ?4)",
                    rusqlite::params![format!("rt:session:{id}"), id, serde_json::to_vec(head).unwrap(), root.successor_head_token()],
                ).unwrap();
                // Only the retained boundary represents this session in the census.
                // Leave its verified metadata and strand rows available to that reader.
                tx.execute("DELETE FROM session_heads WHERE session_id = ?1", [&id])
                    .unwrap();
            }
        }
        mark(&mut shadowed);
        for session in [&headless, &shadowed] {
            insert_census_document(
                &tx,
                &session.id().to_string(),
                0,
                &session.to_persisted_bytes().unwrap(),
            );
        }
        for session in [&body, &older_body, &tail] {
            let digest = insert_census_body(&tx, &session.to_persisted_bytes().unwrap());
            let id = session.id().to_string();
            tx.execute(
                "INSERT INTO runtime_whole_blob_authority (runtime_id, session_id, blob_sha256) VALUES (?1, ?2, ?3)",
                rusqlite::params![format!("rt:session:{id}"), id, digest],
            ).unwrap();
        }
        mark(&mut tail);
        let candidate = insert_census_body(&tx, &tail.to_persisted_bytes().unwrap());
        let id = tail.id().to_string();
        tx.execute(
            "INSERT INTO runtime_whole_blob_provisional_tails (runtime_id, session_id, candidate_blob_sha256) VALUES (?1, ?2, ?3)",
            rusqlite::params![format!("rt:session:{id}"), id, candidate],
        ).unwrap();
        tx.commit().unwrap();
        [
            &head,
            &before,
            &shadowed,
            &headless,
            &boundary,
            &body,
            &older_body,
            &tail,
        ]
        .map(|session| session.id().to_string())
    }

    /// Append raw events at mob event schema `versions` to the journal of the
    /// mob store at `path`.
    fn append_mob_events(path: &Path, versions: &[u32]) {
        let conn = Connection::open(path).unwrap();
        for (index, version) in versions.iter().enumerate() {
            let stored = format!(r#"{{"schema_version":{version},"event":{{}}}}"#);
            conn.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, 'mob', ?2)",
                rusqlite::params![index as i64 + 1, stored.as_bytes()],
            )
            .unwrap();
        }
    }

    /// Every regular file under `dir` with its length and modification time,
    /// SQLite's `-wal`/`-shm` sidecars left out: a read-only open of a WAL
    /// database may touch those, never a database or any other file.
    fn file_facts(dir: &Path) -> BTreeMap<PathBuf, (u64, std::time::SystemTime)> {
        let mut facts = BTreeMap::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(next) = pending.pop() {
            for entry in std::fs::read_dir(&next).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if name.ends_with("-wal") || name.ends_with("-shm") {
                    continue;
                }
                let metadata = std::fs::metadata(&path).unwrap();
                facts.insert(path, (metadata.len(), metadata.modified().unwrap()));
            }
        }
        facts
    }

    /// The findings of `code`, as (path, message); each must be Info.
    fn census_findings(diagnosis: &StorageDiagnosis, code: &str) -> Vec<(PathBuf, String)> {
        diagnosis
            .findings
            .iter()
            .filter(|finding| finding.code == code)
            .map(|finding| {
                assert_eq!(finding.severity, FindingSeverity::Info, "{finding:#?}");
                (
                    finding
                        .path
                        .clone()
                        .expect("a census finding names its path"),
                    finding.message.clone(),
                )
            })
            .collect()
    }

    /// Before going back to an earlier release a host counts the sessions
    /// such a release may refuse to resume. The doctor reports, by Core's
    /// census rule, the sessions of runtime.sqlite whose stored transcript
    /// holds the session's OWN operator-instruction entry after a
    /// conversation row: one finding on the runtime store, Info, with the
    /// count, the models their stored metadata names and how many sessions
    /// of each, and the sentence that the store cannot tell which of them
    /// such a release refuses. It names no session. A session whose entry
    /// stands ahead of the conversation and a session that holds another
    /// session's entry are not counted; a directory without such a session
    /// has no such finding; and the doctor changes no file.
    #[test]
    fn the_doctor_counts_the_sessions_with_their_own_late_instruction_entry() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("with");
        std::fs::create_dir_all(&state).unwrap();
        let runtime = state.join("runtime.sqlite");
        let id = || Session::new().id().to_string();
        let (late, unnamed, leading, copied, other) = (id(), id(), id(), id(), id());
        let prompt =
            || serde_json::json!({"role": "system", "content": "You are a careful assistant."});
        let question = || serde_json::json!({"role": "user", "content": "hello"});
        let entry = |origin: &str| {
            serde_json::json!({
                "role": "system",
                "content": "[meerkat-operator-instructions-v1]",
                "instruction_entry": {
                    "render_version": 1,
                    "origin_session_id": origin,
                    "entry_sequence": 1,
                    "kind": "delta",
                    "target_generation": 1,
                },
            })
        };
        let document = |id: &str, rows: Vec<serde_json::Value>, metadata: serde_json::Value| {
            serde_json::json!({
                "id": id, "version": census_envelope(),
                "messages": rows,
                "metadata": metadata,
            })
            .to_string()
            .into_bytes()
        };
        let naming = |provider: &str, model: &str| serde_json::json!({"session_metadata": {"provider": provider, "model": model}});
        {
            let conn = create_census_runtime_tables(&runtime);
            // Head-less documents: one with its own late entry on a named
            // model, one with its entry ahead of the conversation.
            for (session, body) in [
                (
                    &late,
                    document(
                        &late,
                        vec![prompt(), question(), entry(&late)],
                        naming("gemini", "gemini-3.5-flash"),
                    ),
                ),
                (
                    &leading,
                    document(
                        &leading,
                        vec![prompt(), entry(&leading), question()],
                        naming("gemini", "gemini-3.5-flash"),
                    ),
                ),
            ] {
                insert_census_document(&conn, session, 3, &body);
            }
            // The copied entry keeps its origin, not the owner of the document containing it.
            for (session, body) in [
                (
                    &unnamed,
                    document(
                        &unnamed,
                        vec![prompt(), question(), entry(&unnamed)],
                        serde_json::json!({}),
                    ),
                ),
                (
                    &copied,
                    document(
                        &copied,
                        vec![prompt(), question(), entry(&other)],
                        naming("gemini", "gemini-3.5-flash"),
                    ),
                ),
            ] {
                let digest = insert_census_body(&conn, &body);
                conn.execute(
                    "INSERT INTO runtime_whole_blob_authority (runtime_id, session_id, \
                     blob_sha256) VALUES (?1, ?2, ?3)",
                    rusqlite::params![format!("rt:session:{session}"), session, digest],
                )
                .unwrap();
            }
            let candidate = document(
                &unnamed,
                vec![prompt(), question(), entry(&unnamed)],
                naming("openai", "gpt-5.5"),
            );
            let digest = insert_census_body(&conn, &candidate);
            conn.execute(
                "INSERT INTO runtime_whole_blob_provisional_tails (runtime_id, session_id, candidate_blob_sha256) VALUES (?1, ?2, ?3)",
                rusqlite::params![format!("rt:session:{unnamed}"), unnamed, digest],
            ).unwrap();
        }
        let before = file_facts(&state);

        let diagnosis = diagnose_state_dir_blocking(&scope(&[&state]), None);

        assert_eq!(file_facts(&state), before, "the doctor changes no file");
        let findings = census_findings(
            &diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        );
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert_eq!(findings[0].0, runtime);
        let message = &findings[0].1;
        assert!(
            message.starts_with(
                "2 session(s) of this runtime store hold their own operator-instruction entry \
                 after a conversation row (gemini/gemini-3.5-flash: 1, model not recorded: 1): "
            ),
            "{message}"
        );
        for said in [
            "1 session(s) have provisional content with their own operator-instruction entry after a conversation row (openai/gpt-5.5: 1)",
            "if recovery adopts it",
            "refuses to resume",
            "supports_mid_conversation_system_messages",
            "cannot tell",
        ] {
            assert!(
                message.contains(said),
                "the finding says {said:?}: {message}"
            );
        }
        for session in [&late, &unnamed, &leading, &copied, &other] {
            assert!(
                !message.contains(session.as_str()),
                "the finding names no session: {message}"
            );
        }

        // A directory whose sessions hold no late entry of their own.
        let quiet = temp.path().join("without");
        std::fs::create_dir_all(&quiet).unwrap();
        write_census_runtime_store(&quiet.join("runtime.sqlite"));
        let diagnosis = diagnose_state_dir_blocking(&scope(&[&quiet]), None);
        assert!(
            census_findings(
                &diagnosis,
                FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION
            )
            .is_empty(),
            "no such session, no such finding"
        );
    }

    /// On a gateway a member's session stands in runtime.sqlite as a head of
    /// the co-tenant session store: `open_native_session_pair` opens the
    /// session store on that file and the runtime store head-canonical on the
    /// same file, so such a session is neither a head-less document nor a
    /// WholeBlob body (the forms the row above writes by hand). A head keeps
    /// its row's own metadata map empty and holds the session's metadata out
    /// of line, so the model is read from the head's metadata cells. This row
    /// writes one session through the store's head path after a real run
    /// start applied a change behind a conversation row, and the doctor
    /// counts it under its model, without its session id.
    #[tokio::test]
    async fn the_doctor_names_the_model_of_a_session_written_through_the_head_path() {
        use meerkat_core::session_store::{IncrementalSessionStore, PreparedHeadCanonicalMutation};
        use meerkat_core::types::{InstructionKey, InstructionNamespace};

        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("gateway");
        std::fs::create_dir_all(&state).unwrap();
        let runtime = state.join(crate::storage_layout::RUNTIME_DB_FILE_NAME);
        let mut session = Session::new();
        session
            .set_session_metadata(meerkat_core::SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                model: "claude-haiku-4-5".to_string(),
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
        session.append_system_message("You are a careful assistant.");
        session.push(Message::User(UserMessage::text("hello")));
        session
            .set_session_instruction(meerkat_core::SessionInstructionWrite {
                slot: meerkat_core::InstructionSlot {
                    namespace: InstructionNamespace::new("app.example").unwrap(),
                    key: InstructionKey::new("tone").unwrap(),
                },
                revision: meerkat_core::InstructionRevision::new(1).unwrap(),
                change: meerkat_core::SessionInstructionChange::Activate {
                    body: "Answer formally.".to_string(),
                    content_sha256: None,
                },
            })
            .unwrap();
        let outcome = session
            .apply_run_start_instructions(
                meerkat_core::InstructionRunStart::FreshRun,
                meerkat_core::InstructionLowering::LeadingPrefixOnly,
                None,
            )
            .unwrap();
        assert!(
            matches!(
                outcome,
                meerkat_core::RunStartInstructionOutcome::Applied { .. }
            ),
            "the run start applies the change: {outcome:?}"
        );
        session.push(Message::User(UserMessage::text("next")));
        {
            let store = meerkat_store::SqliteSessionStore::open(runtime.clone()).unwrap();
            let root = PreparedHeadCanonicalMutation::prepare_root(&session).unwrap();
            store
                .apply_prepared_head_canonical_mutation(&root)
                .await
                .unwrap();
        }

        let diagnosis = diagnose_state_dir(&scope(&[&state])).await;

        let findings = census_findings(
            &diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        );
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert_eq!(findings[0].0, runtime);
        let message = &findings[0].1;
        assert!(
            message.starts_with(
                "1 session(s) of this runtime store hold their own operator-instruction entry \
                 after a conversation row (anthropic/claude-haiku-4-5: 1): "
            ),
            "the count, and the model read from the head's out-of-line metadata: {message}"
        );
        assert!(
            !message.contains(&session.id().to_string()),
            "the finding names no session: {message}"
        );
    }

    /// A head of the runtime store counts three live rows and its strand holds
    /// two, so whether the session holds its own late entry is not known.
    /// Core's census counts nothing for the store and names the session;
    /// this finding names no session, so it says that the sessions could not
    /// be counted because one session's rows cannot be read, and keeps that
    /// session's id out.
    #[test]
    fn the_doctor_says_a_session_could_not_be_read_without_naming_it() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("gateway");
        std::fs::create_dir_all(&state).unwrap();
        let runtime = state.join(crate::storage_layout::RUNTIME_DB_FILE_NAME);
        let id = Session::new().id().to_string();
        {
            let conn = Connection::open(&runtime).unwrap();
            conn.execute_batch(
                "CREATE TABLE session_heads (
                     session_id TEXT PRIMARY KEY, version INTEGER, strand TEXT,
                     message_count INTEGER, metadata_json TEXT, head_json BLOB);
                 CREATE TABLE session_strand_messages (
                     session_id TEXT, strand TEXT, seq INTEGER, message_json BLOB);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO session_heads (session_id, version, strand, message_count, \
                 metadata_json, head_json) VALUES (?1, ?2, 'root', 3, '{}', '{}')",
                rusqlite::params![id, census_envelope()],
            )
            .unwrap();
            for (seq, row) in [
                serde_json::json!({"role": "system", "content": "You are a careful assistant."}),
                serde_json::json!({"role": "user", "content": "hello"}),
            ]
            .into_iter()
            .enumerate()
            {
                conn.execute(
                    "INSERT INTO session_strand_messages (session_id, strand, seq, message_json) \
                     VALUES (?1, 'root', ?2, ?3)",
                    rusqlite::params![
                        id,
                        i64::try_from(seq).unwrap(),
                        row.to_string().into_bytes()
                    ],
                )
                .unwrap();
            }
        }

        let diagnosis = diagnose_state_dir_blocking(&scope(&[&state]), None);

        let findings = census_findings(
            &diagnosis,
            FINDING_OPERATOR_INSTRUCTION_ENTRY_AFTER_CONVERSATION,
        );
        assert_eq!(findings.len(), 1, "{findings:#?}");
        assert_eq!(findings[0].0, runtime);
        let message = &findings[0].1;
        assert!(
            message.contains(
                "could not be counted: the live rows of one session cannot be read as the \
                 session store serves them"
            ),
            "the finding says that a session could not be read: {message}"
        );
        assert!(
            !message.contains(&id),
            "the finding names no session: {message}"
        );
    }

    /// Row (RED): the rollback census of a state directory counts, by Core's
    /// rules, what a release on Core 0.9.8 or earlier does not read: the 5
    /// sessions of runtime.sqlite at the operator-instruction envelope (one in
    /// each source); the 3 mob events at the operator-instruction mob event
    /// schema, 2 in the directory's own journal and 1 in a child mob's
    /// journal; and the identity-store rows of the identity census sample in
    /// the directory's own mob store (10 rows: 1 archived, 2 tombstones, 4
    /// unreadable), the child's realm-profile database left out. Each census
    /// reports its total for the directory and one finding per file that
    /// counts above 0, all Info and counts only, and the doctor changes no
    /// file.
    ///
    /// RED on the old tree: the doctor takes no rollback census.
    #[test]
    fn the_rollback_census_counts_a_state_directory_and_writes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let schema = meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION;
        let envelope = census_envelope();
        let event_log = state.join("event_log.sqlite3");
        meerkat_mob::seed_identity_census_rows_for_test(&event_log).unwrap();
        append_mob_events(&event_log, &[schema - 1, schema, schema]);
        let children = state.join("mobs");
        std::fs::create_dir_all(&children).unwrap();
        let child = children.join("mob--child.db");
        drop(meerkat_mob::MobStorage::persistent(&child).unwrap());
        append_mob_events(&child, &[schema]);
        // Not a mob journal: rows here are not counted.
        meerkat_mob::seed_identity_census_rows_for_test(
            &children.join(crate::child_mob_storage::REALM_PROFILE_DATABASE),
        )
        .unwrap();
        let runtime = state.join("runtime.sqlite");
        let session_ids = write_census_runtime_store(&runtime);
        let before = file_facts(state);

        let diagnosis = diagnose_state_dir_blocking(&scope(&[state]), None);

        assert_eq!(file_facts(state), before, "the doctor changes no file");
        let envelope_findings = census_findings(&diagnosis, FINDING_OPERATOR_INSTRUCTION_ENVELOPE);
        assert_eq!(envelope_findings.len(), 2, "{envelope_findings:#?}");
        assert_eq!(envelope_findings[0].0, runtime);
        assert!(
            envelope_findings[0].1.starts_with(&format!(
                "5 session(s) of this runtime store at session envelope {envelope}:"
            )),
            "{envelope_findings:#?}"
        );
        assert_eq!(envelope_findings[1].0, state);
        assert!(
            envelope_findings[1].1.starts_with(&format!(
                "operator-instruction census: 5 session(s) of runtime.sqlite at session \
                 envelope {envelope}. "
            )),
            "{envelope_findings:#?}"
        );

        let event_findings = census_findings(&diagnosis, FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS);
        assert_eq!(event_findings.len(), 3, "{event_findings:#?}");
        assert_eq!(event_findings[0].0, event_log);
        assert!(
            event_findings[0].1.starts_with(&format!(
                "the state directory's own mob journal holds 2 event(s) at mob event schema \
                 {schema}:"
            )),
            "{event_findings:#?}"
        );
        assert_eq!(event_findings[1].0, child);
        assert!(
            event_findings[1].1.starts_with(&format!(
                "this child mob's journal holds 1 event(s) at mob event schema {schema}:"
            )),
            "{event_findings:#?}"
        );
        assert_eq!(event_findings[2].0, state);
        assert!(
            event_findings[2].1.starts_with(&format!(
                "operator-instruction census: 3 mob event(s) at mob event schema {schema} in \
                 2 of 2 mob journal(s). "
            )),
            "{event_findings:#?}"
        );

        let row_findings = census_findings(&diagnosis, FINDING_IDENTITY_STORE_ROWS);
        assert_eq!(row_findings.len(), 2, "{row_findings:#?}");
        assert_eq!(row_findings[0].0, event_log);
        assert!(
            row_findings[0].1.starts_with(
                "10 identity-store row(s) of schema version 2 or later in this mob store (1 \
                 archived, 2 tombstone(s), 4 unreadable):"
            ),
            "{row_findings:#?}"
        );
        assert_eq!(row_findings[1].0, state);
        assert!(
            row_findings[1].1.starts_with(
                "identity-store census: 10 row(s) of schema version 2 or later in 1 of 2 mob \
                 store(s): 1 archived, 2 tombstone(s), 4 unreadable. "
            ),
            "{row_findings:#?}"
        );
        assert!(
            row_findings[1]
                .1
                .contains("is not supported while the total is above 0"),
            "{row_findings:#?}"
        );

        // Counts only: no session id, identity or mob name.
        for (_, message) in envelope_findings
            .iter()
            .chain(&event_findings)
            .chain(&row_findings)
        {
            for name in session_ids.iter().map(String::as_str).chain([
                "store-present",
                "roster-removed",
                meerkat_mob::IDENTITY_CENSUS_TEST_MOB,
                meerkat_mob::IDENTITY_CENSUS_TEST_OTHER_MOB,
                "mob--child",
            ]) {
                assert!(!message.contains(name), "{name} in {message}");
            }
        }
    }

    /// Give the mob store at `path` the creation record of the mob `mob_id`
    /// created by `provenance`, as a create writes it.
    fn record_mob_creation(path: &Path, mob_id: &str, provenance: &meerkat_mob::MobProvenance) {
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "INSERT INTO mob_runtime_incarnations (mob_id, incarnation, origin, provenance, \
             finalized_at_ms) VALUES (?1, ?2, 'created', ?3, NULL)",
            rusqlite::params![
                mob_id,
                meerkat_core::service::MobIncarnationId::mint().to_string(),
                serde_json::to_string(provenance).unwrap(),
            ],
        )
        .unwrap();
    }

    /// Row (RED): the doctor names each mob the host created beside its
    /// launch mob. Of four mob stores under mobs/ (two whose mob the host
    /// created, one a session created, one that holds no mob) it reports
    /// the two, each with what a release from before a gateway hosted such
    /// mobs does with it, and the total for the directory; the launch mob's
    /// own store, whose mob the host created too, is not counted. A
    /// directory without mobs/ counts 0 in one finding. A file under mobs/
    /// that is no mob store is reported as not read and makes the total
    /// partial. Every finding is Info and names no mob, and the doctor
    /// changes no file.
    ///
    /// RED on the old tree: the doctor does not read who created a mob.
    #[test]
    fn the_doctor_names_each_mob_the_host_created() {
        const CODE: &str = "host-created-mobs";
        let host = meerkat_mob::MobProvenance::Host;
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let event_log = state.join("event_log.sqlite3");
        drop(meerkat_mob::MobStorage::persistent(&event_log).unwrap());
        record_mob_creation(&event_log, "census-launch", &host);
        let children = state.join("mobs");
        std::fs::create_dir_all(&children).unwrap();
        let hosts_first = children.join("mob--hosts-first.db");
        let hosts_second = children.join("mob--hosts-second.db");
        let sessions = children.join("mob--sessions.db");
        let holds_none = children.join("mob--unused.db");
        for store in [&hosts_first, &hosts_second, &sessions, &holds_none] {
            drop(meerkat_mob::MobStorage::persistent(store).unwrap());
        }
        record_mob_creation(&hosts_first, "census-desk", &host);
        record_mob_creation(&hosts_second, "census-night-desk", &host);
        record_mob_creation(
            &sessions,
            "census-errand",
            &meerkat_mob::MobProvenance::Session {
                session_id: meerkat_core::SessionId::new(),
            },
        );
        let before = file_facts(state);

        let diagnosis = diagnose_state_dir_blocking(&scope(&[state]), None);

        assert_eq!(file_facts(state), before, "the doctor changes no file");
        let findings = census_findings(&diagnosis, CODE);
        assert_eq!(findings.len(), 3, "{findings:#?}");
        for (finding, store) in findings.iter().zip([&hosts_first, &hosts_second]) {
            assert_eq!(&finding.0, store, "{findings:#?}");
            assert!(
                finding.1.starts_with(
                    "this mob store holds a mob the host created beside its launch mob: a \
                     release from before a gateway hosted mobs beside its launch mob restores \
                     it as a plain mob, without Meta's identity plane."
                ),
                "{findings:#?}"
            );
        }
        assert_eq!(findings[2].0, state);
        assert!(
            findings[2].1.starts_with(
                "hosted-mob census: 2 mob(s) the host created beside its launch mob in 4 mob \
                 store(s) under mobs/. A release from before a gateway hosted mobs beside its \
                 launch mob restores each of them as a plain mob, without Meta's identity plane;"
            ),
            "{findings:#?}"
        );
        for (_, message) in &findings {
            for name in [
                "census-launch",
                "census-desk",
                "census-night-desk",
                "census-errand",
            ] {
                assert!(!message.contains(name), "{name} in {message}");
            }
        }

        let none = tempfile::tempdir().unwrap();
        let diagnosis = diagnose_state_dir_blocking(&scope(&[none.path()]), None);
        let findings = census_findings(&diagnosis, CODE);
        assert_eq!(
            findings,
            vec![(
                none.path().to_path_buf(),
                "hosted-mob census: 0 mob(s) the host created beside its launch mob in 0 mob \
                 store(s) under mobs/"
                    .to_string()
            )]
        );

        let partial = tempfile::tempdir().unwrap();
        let children = partial.path().join("mobs");
        std::fs::create_dir_all(&children).unwrap();
        let hosts = children.join("mob--hosts.db");
        drop(meerkat_mob::MobStorage::persistent(&hosts).unwrap());
        record_mob_creation(&hosts, "census-desk", &host);
        let no_store = children.join("mob--no-store.db");
        std::fs::write(&no_store, b"this file is not a SQLite database").unwrap();
        let diagnosis = diagnose_state_dir_blocking(&scope(&[partial.path()]), None);
        let findings = census_findings(&diagnosis, CODE);
        assert_eq!(findings.len(), 3, "{findings:#?}");
        assert_eq!(findings[0].0, hosts);
        assert_eq!(findings[1].0, no_store);
        assert!(
            findings[1]
                .1
                .starts_with("who created the mob of this mob store could not be read: "),
            "{findings:#?}"
        );
        assert_eq!(findings[2].0, partial.path());
        assert!(
            findings[2].1.starts_with(
                "hosted-mob census: 1 mob(s) the host created beside its launch mob in 1 mob \
                 store(s) under mobs/. "
            ) && findings[2]
                .1
                .ends_with("; 1 mob store(s) could not be counted, so the total is partial"),
            "{findings:#?}"
        );
    }

    /// Row: a mob store that predates creation records (one an earlier
    /// release wrote, whose schema has no table for them) holds no record of
    /// who created its mob. The doctor says so of that store, in a finding
    /// of its own, and does not count it: the total is partial. It reads the
    /// store as it is and migrates nothing.
    #[test]
    fn the_doctor_says_of_a_store_that_predates_creation_records_that_its_creator_is_recorded_nowhere()
     {
        const CODE: &str = "host-created-mobs";
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let children = state.join("mobs");
        std::fs::create_dir_all(&children).unwrap();
        let hosts = children.join("mob--hosts.db");
        drop(meerkat_mob::MobStorage::persistent(&hosts).unwrap());
        record_mob_creation(&hosts, "census-desk", &meerkat_mob::MobProvenance::Host);
        let earlier = children.join("mob--earlier.db");
        meerkat_mob::seed_store_that_predates_creation_records_for_test(&earlier).unwrap();
        let before = file_facts(state);

        let diagnosis = diagnose_state_dir_blocking(&scope(&[state]), None);

        assert_eq!(file_facts(state), before, "the doctor changes no file");
        let findings = census_findings(&diagnosis, CODE);
        assert_eq!(findings.len(), 3, "{findings:#?}");
        assert_eq!(findings[0].0, earlier, "{findings:#?}");
        assert!(
            findings[0].1.starts_with(
                "this mob store predates creation records: who created its mob is recorded nowhere"
            ),
            "{findings:#?}"
        );
        assert_eq!(findings[1].0, hosts, "{findings:#?}");
        assert_eq!(findings[2].0, state);
        assert!(
            findings[2].1.starts_with(
                "hosted-mob census: 1 mob(s) the host created beside its launch mob in 1 mob \
                 store(s) under mobs/. "
            ) && findings[2]
                .1
                .ends_with("; 1 mob store(s) could not be counted, so the total is partial"),
            "{findings:#?}"
        );
    }

    /// Row (RED): an empty state directory, and a fresh one whose stores hold
    /// nothing a rollback refuses, each read 0 in every census, in one Info
    /// finding per census for the directory and none per file, and the
    /// doctor reports no warning or error for them.
    ///
    /// RED on the old tree: the doctor takes no rollback census.
    #[test]
    fn an_empty_or_fresh_state_directory_counts_zero_without_a_warning() {
        let empty = tempfile::tempdir().unwrap();
        let fresh = tempfile::tempdir().unwrap();
        drop(meerkat_mob::MobStorage::persistent(fresh.path().join("event_log.sqlite3")).unwrap());
        std::fs::create_dir_all(fresh.path().join("mobs")).unwrap();
        drop(
            meerkat_mob::MobStorage::persistent(fresh.path().join("mobs").join("mob--fresh.db"))
                .unwrap(),
        );
        drop(create_census_runtime_tables(
            &fresh.path().join("runtime.sqlite"),
        ));
        let schema = meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION;
        let envelope = census_envelope();
        for (state, stores, runtime_note) in [
            (
                empty.path(),
                0,
                " (the state directory holds no runtime.sqlite)",
            ),
            (fresh.path(), 2, ""),
        ] {
            let diagnosis = diagnose_state_dir_blocking(&scope(&[state]), None);
            let loud: Vec<&StorageFinding> = diagnosis
                .findings
                .iter()
                .filter(|finding| finding.severity != FindingSeverity::Info)
                .collect();
            assert!(loud.is_empty(), "{}: {loud:#?}", state.display());
            for (code, message) in [
                (
                    FINDING_OPERATOR_INSTRUCTION_ENVELOPE,
                    format!(
                        "operator-instruction census: 0 session(s) of runtime.sqlite at \
                         session envelope {envelope}{runtime_note}"
                    ),
                ),
                (
                    FINDING_OPERATOR_INSTRUCTION_MOB_EVENTS,
                    format!(
                        "operator-instruction census: 0 mob event(s) at mob event schema \
                         {schema} in 0 of {stores} mob journal(s)"
                    ),
                ),
                (
                    FINDING_IDENTITY_STORE_ROWS,
                    format!(
                        "identity-store census: 0 row(s) of schema version 2 or later in 0 of \
                         {stores} mob store(s): 0 archived, 0 tombstone(s), 0 unreadable"
                    ),
                ),
                (
                    FINDING_IDENTITY_TOOL_CHOICES,
                    format!(
                        "identity tool choice census: 0 identity-store row(s) hold a tool \
                         choice of their own in 0 of {stores} mob store(s) (0 unreadable, for \
                         which that is not known)"
                    ),
                ),
            ] {
                assert_eq!(
                    census_findings(&diagnosis, code),
                    vec![(state.to_path_buf(), message)],
                    "{}",
                    state.display()
                );
            }
        }
    }

    /// Row: the census of tool choices counts, for each mob store of a
    /// state directory that holds identity-store rows, the rows that hold a
    /// tool choice of their own and the rows this build cannot read, for
    /// which that is not known, and the two totals for the directory. The
    /// directory's own store holds rows that follow their profiles and a
    /// tombstone: 0 and 0. One child store holds two rows that switch a
    /// family on, one of them archived: 2 and 0. Another holds such a row
    /// and a row this build cannot read: 1 and 1. A child store with no
    /// rows gets no finding of its own. Every finding is Info and carries
    /// counts only, and the doctor changes no file.
    #[test]
    fn the_tool_choice_census_counts_each_mob_store_and_writes_nothing() {
        use meerkat_mob::IdentityToolChoiceTestRow as Row;
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let children = state.join("mobs");
        std::fs::create_dir_all(&children).unwrap();
        let seeded = |path: PathBuf, rows: &[Row]| {
            meerkat_mob::seed_identity_tool_choice_rows_for_test(&path, rows).unwrap();
            path
        };
        let own = seeded(
            state.join("event_log.sqlite3"),
            &[Row::NoChoice, Row::NoChoice, Row::Tombstone],
        );
        let chosen = seeded(
            children.join("mob--chosen.db"),
            &[Row::NoChoice, Row::Choice, Row::ArchivedChoice],
        );
        seeded(children.join("mob--no-rows.db"), &[]);
        let unreadable = seeded(
            children.join("mob--unreadable.db"),
            &[Row::Choice, Row::Unreadable, Row::NoChoice],
        );
        let before = file_facts(state);

        let diagnosis = diagnose_state_dir_blocking(&scope(&[state]), None);

        assert_eq!(file_facts(state), before, "the doctor changes no file");
        let loud: Vec<&StorageFinding> = diagnosis
            .findings
            .iter()
            .filter(|finding| finding.severity != FindingSeverity::Info)
            .collect();
        assert!(loud.is_empty(), "{loud:#?}");
        let per_store = |tool_choices: usize, unreadable: usize| {
            format!(
                "{tool_choices} identity-store row(s) of this mob store hold a tool choice of \
                 their own ({unreadable} unreadable, for which that is not known)"
            )
        };
        let findings = census_findings(&diagnosis, FINDING_IDENTITY_TOOL_CHOICES);
        assert_eq!(
            findings,
            vec![
                (own, per_store(0, 0)),
                (chosen, per_store(2, 0)),
                (unreadable, per_store(1, 1)),
                (
                    state.to_path_buf(),
                    "identity tool choice census: 3 identity-store row(s) hold a tool choice \
                     of their own in 2 of 4 mob store(s) (1 unreadable, for which that is not \
                     known). These are saved choices, not a count of tools available to live members"
                        .to_string()
                ),
            ]
        );
        // Counts only: no identity or mob name.
        for (_, message) in &findings {
            for name in ["row-", meerkat_mob::IDENTITY_TOOL_CHOICE_TEST_MOB] {
                assert!(!message.contains(name), "{message}");
            }
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod registered_artifact_finding_tests {
    use super::*;

    const DAY: std::time::Duration = std::time::Duration::from_hours(24);

    /// A file of `bytes` bytes at `path`, last modified `days` days ago.
    fn artifact(path: &Path, bytes: usize, days: u32) {
        std::fs::create_dir_all(path.parent().expect("a parent directory")).unwrap();
        std::fs::write(path, vec![0_u8; bytes]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - DAY * days)
            .unwrap();
    }

    /// The message of the one finding `code` at `path`.
    fn message_at(diagnosis: &StorageDiagnosis, code: &str, path: &Path) -> String {
        let found: Vec<&StorageFinding> = diagnosis
            .findings
            .iter()
            .filter(|finding| finding.code == code && finding.path.as_deref() == Some(path))
            .collect();
        assert_eq!(
            found.len(),
            1,
            "{code} at {}: {:?}",
            path.display(),
            diagnosis.findings
        );
        found[0].message.clone()
    }

    /// A registered backup or quarantined file takes space until somebody
    /// removes it, so its finding says how large and how old it is (the two
    /// numbers `meta_gateway storage-prune` prints for it) and names that
    /// verb with the state directory to give it: at the directory's root
    /// and beside the realm files of a memory root alike.
    #[tokio::test]
    async fn a_registered_artifact_finding_names_its_size_its_age_and_the_prune_verb() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let backup = state.join("runtime.sqlite.pre-0.9.4-1700000000.native-migration");
        artifact(&backup, 4096, 45);
        let quarantine = state.join("continuity.sqlite3.corrupt-1700000001");
        artifact(&quarantine, 512, 3);
        let memory_quarantine = state.join("agent-memory").join("alpha.sqlite3.corrupt-42");
        artifact(&memory_quarantine, 7, 0);

        let diagnosis = diagnose_state_dir(&DiagnoseScope::new(vec![state.to_path_buf()])).await;

        let verb = format!(
            "`meta_gateway storage-prune --state-dir {}` removes registered artifacts by age (a \
             dry run unless `--apply`)",
            state.display()
        );
        assert_eq!(
            message_at(&diagnosis, FINDING_BACKUP_ARTIFACT, &backup),
            format!(
                "migration backup artifact (`*.pre-<version>-<timestamp>`): 4096 bytes, 45 \
                 day(s) old; {verb}"
            )
        );
        assert_eq!(
            message_at(&diagnosis, FINDING_QUARANTINE_ARTIFACT, &quarantine),
            format!(
                "quarantined corrupt file (kept for inspection): 512 bytes, 3 day(s) old; {verb}"
            )
        );
        assert_eq!(
            message_at(&diagnosis, FINDING_QUARANTINE_ARTIFACT, &memory_quarantine),
            format!(
                "quarantined corrupt file (kept for inspection): 7 bytes, 0 day(s) old; {verb}"
            )
        );
        // The numbers are the verb's own.
        let listed = crate::storage_migrate::enumerate_state_dir_artifacts(state);
        for (path, bytes, age_days) in [
            (&backup, 4096, 45),
            (&quarantine, 512, 3),
            (&memory_quarantine, 7, 0),
        ] {
            let entry = listed
                .iter()
                .find(|entry| &entry.path == path)
                .expect("the verb lists the artifact");
            assert_eq!((entry.bytes, entry.age_days), (bytes, age_days));
        }
    }

    /// The directory that holds the stores of the mobs a launch hosts is one
    /// the doctor reports registered artifacts in, so the verb lists it: the
    /// finding of an artifact there names the verb with the state directory,
    /// as every other does, and the verb's listing holds the artifact with
    /// the same two numbers.
    #[tokio::test]
    async fn an_artifact_beside_the_hosted_mobs_stores_is_sent_to_the_prune_verb_too() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let backup =
            crate::child_mob_storage::child_mob_root(state).join("mob-a.db.pre-0.9.4-1700000000");
        artifact(&backup, 1024, 12);
        assert_ne!(backup.parent(), Some(state), "a directory of its own");

        let diagnosis = diagnose_state_dir(&DiagnoseScope::new(vec![state.to_path_buf()])).await;

        assert_eq!(
            message_at(&diagnosis, FINDING_BACKUP_ARTIFACT, &backup),
            format!(
                "migration backup artifact (`*.pre-<version>-<timestamp>`): 1024 bytes, 12 day(s) \
                 old; `meta_gateway storage-prune --state-dir {}` removes registered artifacts \
                 by age (a dry run unless `--apply`)",
                state.display()
            )
        );
        let listed = crate::storage_migrate::enumerate_state_dir_artifacts(state);
        let entry = listed
            .iter()
            .find(|entry| entry.path == backup)
            .expect("the verb lists the artifact");
        assert_eq!((entry.bytes, entry.age_days), (1024, 12));
    }

    /// The verb lists a registered artifact wherever the doctor reports one:
    /// at the state directory's root, beside the realm files of a memory
    /// root, in the memory directory of a hosted mob and beside the stores of
    /// the hosted mobs. No finding sends a person to a verb that does not
    /// list the file it is about.
    #[tokio::test]
    async fn the_prune_verb_lists_every_registered_artifact_the_doctor_reports() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let memory_root = state.join("agent-memory");
        let mobs = crate::child_mob_storage::child_mob_root(state);
        let artifacts = [
            state.join("runtime.sqlite.pre-0.9.4-1700000000.native-migration"),
            state.join("continuity.sqlite3.corrupt-1700000001"),
            memory_root.join("alpha.sqlite3.corrupt-42"),
            memory_root
                .join(HOSTED_MOBS_DIR)
                .join("mob-a")
                .join("alpha.sqlite3.pre-0.9.4-1700000002"),
            mobs.join("mob-a.db.pre-0.9.4-1700000003"),
            mobs.join("mob-a.db.corrupt-1700000004"),
            mobs.join(format!(
                "{}.pre-0.9.4-1700000005.native-migration",
                crate::child_mob_storage::REALM_PROFILE_DATABASE
            )),
        ];
        for (days, path) in (0_u32..).zip(&artifacts) {
            artifact(path, 16, days);
        }
        let artifacts: std::collections::BTreeSet<PathBuf> = artifacts.into_iter().collect();

        let diagnosis = diagnose_state_dir(&DiagnoseScope::new(vec![state.to_path_buf()])).await;

        let reported: std::collections::BTreeSet<PathBuf> = diagnosis
            .findings
            .iter()
            .filter(|finding| {
                finding.code == FINDING_BACKUP_ARTIFACT
                    || finding.code == FINDING_QUARANTINE_ARTIFACT
            })
            .filter_map(|finding| finding.path.clone())
            .collect();
        assert_eq!(reported, artifacts, "the doctor reports each of them");
        let listed: std::collections::BTreeSet<PathBuf> =
            crate::storage_migrate::enumerate_state_dir_artifacts(state)
                .into_iter()
                .map(|entry| entry.path)
                .collect();
        assert_eq!(
            listed, reported,
            "the verb lists what the doctor reports, and nothing else"
        );
    }
}
