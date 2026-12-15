//! [`SpiRuntimeStore`]: the in-memory runtime store's semantics, written
//! through to a host store before every answer.
//!
//! Every method runs the in-memory store's own implementation
//! ([`InMemoryRuntimeStore`], WholeBlobV1) under the locks of the scopes
//! its arguments name, inside a change capture ([`journal::capture`]):
//!
//! 1. take the realm gate shared (cross-scope reads take it exclusive,
//!    waiting outside its queue while a commit settles slowly or waits for
//!    a stopped writer, see `SpiRuntimeStore::exclusive_gate`);
//! 2. a mutation checks the self-fence first ([`SpiRealm::ensure_lease`]),
//!    so a writer past its window changes nothing;
//! 3. lock the named scopes in order, refuse poisoned ones, and load a body
//!    that is not resident yet; a mutation checks the self-fence again,
//!    since the lock waits may have outlasted the window;
//! 4. run the in-memory method, recording every map entry it touches. A
//!    mutation hands itself, with the scopes and the gate, to a task of its
//!    own before this step, and steps 4 to 6 run there whether or not the
//!    caller still waits: a caller dropped before the hand-off changed
//!    nothing, and one dropped after it never leaves memory holding a
//!    change the host did not get. A read that changes memory stays on its
//!    caller: from its change until the hand-off of step 6, a dropped call
//!    poisons the locked scopes ([`ArmedScopes`]);
//! 5. refuse and poison when it touched a scope it did not lock;
//! 6. export the touched entries and hand them, with the scopes and the
//!    gate, to a task that commits them to the host as one batch
//!    ([`SpiRealm::commit`]) and adopts it, or poisons, whether or not the
//!    caller still waits; the call answers once it settled.
//!
//! Which scopes each method names is written beside it; the capture, not the
//! list, decides what is committed, and a touch outside the list is a typed
//! refusal.
//!
//! **Store-wide reads** answer from memory under the realm gate held
//! exclusive (no commit in flight). Each depends only on the scope families
//! it reads, so a poisoned or quarantined scope of another family (a mob
//! event log, a Meta document) refuses none of them. Where a read enumerates
//! the runtimes, a poisoned or quarantined runtime is never left out: the
//! recovery scan lists it as holding work, the delivery authority listing
//! per runtime names it unavailable, and the reads that cannot answer for it
//! (the session catalog listing, the controller custody, the delivery
//! authority listing as a whole) refuse typed while a runtime scope is
//! poisoned or quarantined. A quarantined runtime is one whose scope the
//! store reports conflicted ([`SpiRealm::quarantined_scopes`]): the open
//! skips it, and every call naming it refuses typed until it is repaired in
//! the store and the realm is reopened. One whose store name hashes its id
//! (an id over 200 bytes, or with a control character) and that no call
//! named is known by that name only: the reads that list runtimes by id
//! cannot name it, so they refuse typed, naming its scope, until a call
//! names it.
//!
//! **Calls over every session.**
//! [`SpiRuntimeStore::sessions_holding_segments`] and
//! [`SpiRuntimeStore::save_session_documents_whole`] visit the runtime
//! scopes one by one, up to 16 at once, each under its own lock with the
//! gate shared, as a single-scope call does. They answer per session: a
//! poisoned or quarantined runtime is named in the answer with its refusal,
//! never left out.
//!
//! **One call, one batch.** Every change one in-memory call makes to a
//! runtime lands in the same host batch. In particular a run boundary commit
//! removes the run's provisional tail and consumes its inputs in ONE batch,
//! as the SQLite store does in one transaction: a resumable run's boundary
//! has therefore never committed while its tail survives, and the input
//! requeue on a release relies on it. Mob host bindings and their revocations are this adapter's own
//! record scopes (the in-memory store does not support them); they follow
//! the SQLite store's semantics exactly (`SqliteRuntimeStore`'s
//! `*_mob_host_*` methods).
//!
//! Scoped tool grants are this adapter's own scopes too, with the SQLite
//! store's semantics (`SqliteRuntimeStore`'s `*_tool_grant*` methods): one
//! record scope per grant, its head holding the stored row and the subject's
//! key, and one record scope per subject whose rows are the subject's audit
//! log. A lifecycle write commits the grant's head and its audit rows in one
//! batch.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex};

use futures::{StreamExt as _, TryStreamExt as _};
use meerkat_core::host_store::ScopeKind;
use meerkat_core::lifecycle::{InputId, RunBoundaryReceipt, RunId};
use tokio::sync::RwLock;

use super::SpiError;
use super::handoff::{GateShareWait, GateWholeWait, LockKey};
use super::realm::{
    ArmedScopes, FoldedRows, ScopeCell, ScopeDelta, ScopeFamily, ScopeGuard, ScopeId, ScopeState,
    SpiRealm,
};
use super::segments::{self, SegmentedDocuments};
use super::writer_fence::ScopePoisonCause;
use crate::identifiers::{IdempotencyKey, LogicalRuntimeId};
use crate::input_state::{InputStatePersistenceRecord, StoredInputState};
use crate::ops_lifecycle::PersistedOpsSnapshot;
use crate::store::memory::journal::{self, TouchScope, Touches};
use crate::store::memory::journal_image::{BOOT_FACTS_KEY, ScopeExport};
use crate::store::recovery_obligation::{
    BootFactsV1, boot_facts_predate_ops_fold, runtime_holds_recovery_work, runtime_is_archived,
};
use crate::store::{
    AuthOAuthFlowSnapshotUpdate, CommittedWholeBlobProvisionalTail, CommittedWholeBlobSnapshot,
    ContinuationAdmission, ContinuationAdmissionOutcome, ContinuationAdmissionTransition,
    ContinuationKeyBinding, ExactInputStateObservation, FencedInputStateBatchCasOutcome,
    FencedMachineLifecycleCasOutcome, InMemoryRuntimeStore,
    InputStateBatchCasImplementationProfile, InputStateBatchCasOutcome, InputStateRow,
    KeyedRuntimeDeliveryCasOutcome, MachineLifecycleCasOutcome, MachineLifecycleCommit,
    MachineLifecycleExpectedVersion, MachineLifecycleObservation, PreparedRecoveryInputSnapshot,
    PreparedWholeBlobProvisionalTail, PreparedWholeBlobRewriteStoreParts,
    PreparedWholeBlobSnapshotCas, QuarantinedToolGrant, RecoveryInputSetRevision,
    RecoveryInputStateMutation, RefusedScope, RuntimeDeliveryAuthorityCasOutcome,
    RuntimeDeliveryAuthorityListing, RuntimeDeliveryAuthorityRecord, RuntimeDeliveryStoreRecord,
    RuntimeSessionAuthority, RuntimeSessionAuthorityOps, RuntimeSessionAuthorityReadCost,
    RuntimeSessionCatalogEntry, RuntimeSessionResumeObservation, RuntimeStore, RuntimeStoreError,
    RuntimeStoreWriteFence, SerializedSessionSnapshot, UnavailableRuntime,
    WholeBlobProvisionalTailAuthority, WholeBlobSnapshotCasOutcome, WholeBlobStoreAuthority,
};

/// How often a cross-scope read waiting outside the gate's queue for a slow
/// settle tries the gate again ([`SpiRuntimeStore::exclusive_gate`]).
const SLOW_SETTLE_RETRY: std::time::Duration = std::time::Duration::from_millis(50);

/// The step a call's wait for a share of the gate is reported as when it
/// lasts ([`meerkat_core::slow_await::warn_if_slow`]).
const GATE_SHARE_WAIT_STEP: &str = "host store: wait for a share of the runtime store's gate";

/// The step a cross-scope read's wait for the gate whole is reported as
/// when it lasts.
const GATE_WHOLE_WAIT_STEP: &str = "host store: wait for the runtime store's gate, whole";

/// One runtime: a session scope. Its head pins the catalog entry, the
/// machine lifecycle, the delivery authority and the boot facts; its rows
/// carry the rest (see `journal_image`).
pub const RUNTIME_FAMILY: ScopeFamily = ScopeFamily {
    tag: "rt",
    kind: ScopeKind::Session,
    pinned: &["cat", "lc", "rda", BOOT_FACTS_KEY],
};

/// One continuation key binding: a record scope keyed by owner and key.
pub(crate) const KEY_BINDING_FAMILY: ScopeFamily = ScopeFamily {
    tag: "ck",
    kind: ScopeKind::Record,
    pinned: &["v"],
};

/// One direct member's incarnation high water: a record scope keyed by the
/// member session id.
pub(crate) const MEMBER_HIGH_WATER_FAMILY: ScopeFamily = ScopeFamily {
    tag: "dmh",
    kind: ScopeKind::Record,
    pinned: &["v"],
};

/// One mob's host binding record: a record scope keyed by the mob id.
pub(crate) const MOB_HOST_BINDING_FAMILY: ScopeFamily = ScopeFamily {
    tag: "mhb",
    kind: ScopeKind::Record,
    pinned: &["v"],
};

/// One mob's host revocation receipt: a record scope keyed by the mob id.
pub(crate) const MOB_HOST_REVOCATION_FAMILY: ScopeFamily = ScopeFamily {
    tag: "mhr",
    kind: ScopeKind::Record,
    pinned: &["v"],
};

/// One scoped tool grant: a record scope keyed by the grant id. Its head
/// pins the stored row (`v`) and the key of the subject it is filed under
/// (`s`).
pub(crate) const TOOL_GRANT_FAMILY: ScopeFamily = ScopeFamily {
    tag: "tg",
    kind: ScopeKind::Record,
    pinned: &["v", "s"],
};

/// One subject's scoped tool grant audit log: a record scope keyed by the
/// subject's key. Each row entry is one audit row, keyed by its sequence
/// ([`tool_grant_audit_entry_key`]); nothing is pinned, so the log loads on
/// its first read or append in a process.
pub(crate) const TOOL_GRANT_AUDIT_FAMILY: ScopeFamily = ScopeFamily {
    tag: "tga",
    kind: ScopeKind::Record,
    pinned: &[],
};

/// A tool grant's subject entry.
const TOOL_GRANT_SUBJECT_ENTRY: &str = "s";

/// The single entry of a record scope.
const RECORD_ENTRY: &str = "v";

/// How many runtimes [`SpiRuntimeStore::open`] reads from the host at once:
/// the head entries each runtime keeps as chunks, and the body of each
/// runtime recovery must act on. It is 16, the default restore concurrency
/// of a mob resume (meerkat-mob's `MobBuilder::with_resume_restore_concurrency`):
/// the open runs before any mob is built, so it has a bound of its own. One
/// runtime's reads stay in order: its rows 16 per `read_rows` call, then its
/// chunks one after another.
pub(crate) const BOOT_LOAD_CONCURRENCY: usize = 16;

fn runtime_id_scope(runtime_id: &LogicalRuntimeId) -> ScopeId {
    ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone())
}

/// A key binding's scope key: the owner's length, `:`, the owner, then the
/// key (injective over owner and key pairs).
fn binding_key(owner: &str, key: &str) -> String {
    format!("{}:{owner}{key}", owner.len())
}

fn split_binding_key(scope_key: &str) -> Result<(String, String), SpiError> {
    let (len, rest) = scope_key
        .split_once(':')
        .ok_or_else(|| SpiError::Corrupt(format!("key binding scope key {scope_key:?}")))?;
    let len: usize = len
        .parse()
        .map_err(|_| SpiError::Corrupt(format!("key binding scope key {scope_key:?}")))?;
    if !rest.is_char_boundary(len.min(rest.len())) || len > rest.len() {
        return Err(SpiError::Corrupt(format!(
            "key binding scope key {scope_key:?}"
        )));
    }
    let (owner, key) = rest.split_at(len);
    Ok((owner.to_string(), key.to_string()))
}

fn key_binding_scope(owner: &str, key: &str) -> ScopeId {
    ScopeId::new(KEY_BINDING_FAMILY, binding_key(owner, key))
}

fn member_high_water_scope(member_session_id: &str) -> ScopeId {
    ScopeId::new(MEMBER_HIGH_WATER_FAMILY, member_session_id)
}

fn mob_host_binding_scope(mob_id: &str) -> ScopeId {
    ScopeId::new(MOB_HOST_BINDING_FAMILY, mob_id)
}

fn mob_host_revocation_scope(mob_id: &str) -> ScopeId {
    ScopeId::new(MOB_HOST_REVOCATION_FAMILY, mob_id)
}

fn tool_grant_scope(grant_id: &str) -> ScopeId {
    ScopeId::new(TOOL_GRANT_FAMILY, grant_id)
}

fn tool_grant_audit_scope(subject_key: &str) -> ScopeId {
    ScopeId::new(TOOL_GRANT_AUDIT_FAMILY, subject_key)
}

/// An audit row's entry key: its sequence, zero padded, so the entries'
/// key order is their sequence order.
fn tool_grant_audit_entry_key(sequence: u64) -> String {
    format!("{sequence:020}")
}

fn scope_id_of(scope: &TouchScope) -> ScopeId {
    match scope {
        TouchScope::Runtime(runtime_id) => ScopeId::new(RUNTIME_FAMILY, runtime_id.clone()),
        TouchScope::KeyBinding { owner, key } => key_binding_scope(owner, key),
        TouchScope::MemberHighWater(member) => member_high_water_scope(member),
    }
}

fn touch_scope_of(id: &ScopeId) -> Result<Option<TouchScope>, SpiError> {
    Ok(match id.family.tag {
        tag if tag == RUNTIME_FAMILY.tag => Some(TouchScope::Runtime(id.key.clone())),
        tag if tag == KEY_BINDING_FAMILY.tag => {
            let (owner, key) = split_binding_key(&id.key)?;
            Some(TouchScope::KeyBinding { owner, key })
        }
        tag if tag == MEMBER_HIGH_WATER_FAMILY.tag => {
            Some(TouchScope::MemberHighWater(id.key.clone()))
        }
        _ => None,
    })
}

fn memory_error(error: RuntimeStoreError) -> SpiError {
    SpiError::Corrupt(error.to_string())
}

/// Whether a runtime's pinned boot facts were written before the ops
/// lifecycle's work was folded into them, for a runtime that is not
/// archived ([`runtime_is_archived`] over its `cat` and `lc` entries): they
/// may leave out an undelivered background completion or a running
/// detached job wait, so the obligation scan lists the runtime as holding
/// work (fail closed) until its next commit pins the folded form. A head
/// without boot facts holds no rows at all, so it owes nothing.
pub(super) fn head_predates_ops_fold(
    pinned: &BTreeMap<String, Arc<Vec<u8>>>,
) -> Result<bool, SpiError> {
    let Some(facts) = pinned.get(BOOT_FACTS_KEY) else {
        return Ok(false);
    };
    if !boot_facts_predate_ops_fold(facts) {
        return Ok(false);
    }
    let catalog = pinned
        .get("cat")
        .map(|bytes| serde_json::from_slice::<RuntimeSessionCatalogEntry>(bytes))
        .transpose()
        .map_err(|error| SpiError::Corrupt(format!("catalog entry: {error}")))?;
    let lifecycle = pinned.get("lc").map(|bytes| bytes.as_slice());
    Ok(!runtime_is_archived(catalog.as_ref(), lifecycle))
}

/// Whether a runtime's body loads at boot: recovery must act on it, by the
/// predicate the obligation scan asks
/// (`runtime_has_recovery_obligation`) over its pinned entries. An archived
/// runtime ([`runtime_is_archived`]: its `cat` entry carries the Archived
/// terminal, or its `lc` entry names a Retired or Destroyed runtime) never
/// loads at boot, and its boot facts are not read.
pub(super) fn needs_body_at_boot(
    pinned: &BTreeMap<String, Arc<Vec<u8>>>,
) -> Result<bool, SpiError> {
    let catalog = pinned
        .get("cat")
        .map(|bytes| serde_json::from_slice::<RuntimeSessionCatalogEntry>(bytes))
        .transpose()
        .map_err(|error| SpiError::Corrupt(format!("catalog entry: {error}")))?;
    let lifecycle = pinned.get("lc").map(|bytes| bytes.as_slice());
    if runtime_is_archived(catalog.as_ref(), lifecycle) {
        return Ok(false);
    }
    let facts = match pinned.get(BOOT_FACTS_KEY) {
        Some(bytes) => BootFactsV1::decode(bytes).map_err(memory_error)?,
        None => BootFactsV1::default(),
    };
    Ok(runtime_holds_recovery_work(&facts, lifecycle))
}

/// The changes one scope's export makes: every whole group's entries, the
/// group's committed entries it no longer has as removals, and the single
/// entries. A later change of one key replaces an earlier one.
fn changes_of(state: &ScopeState, export: &ScopeExport) -> Vec<(String, Option<Arc<Vec<u8>>>)> {
    let mut changes: BTreeMap<String, Option<Arc<Vec<u8>>>> = BTreeMap::new();
    for (group, entries) in &export.whole {
        let present: HashSet<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
        for key in state.entry_keys_in_group(group) {
            if !present.contains(key.as_str()) {
                changes.insert(key, None);
            }
        }
        for (key, value) in entries {
            changes.insert(key.clone(), Some(Arc::clone(value)));
        }
    }
    for (key, value) in &export.entries {
        changes.insert(key.clone(), value.clone());
    }
    changes.into_iter().collect()
}

/// What the reads of one session are told of its committed state without
/// taking its scope: the answers the in-memory store gave for them when the
/// adapter published it ([`SpiRuntimeStore::publish_committed_session`]),
/// under the scope's lock and with no change of memory in flight.
///
/// The three answers of the session's status are what memory holds of every
/// session, loaded or not: a view always has them, each as memory answered
/// it, a failure included. Nothing a host does makes one of the three fail;
/// a view that left a failed answer out would send its reader to the
/// scope's lock, behind whatever save holds the session. A failure is not
/// kept past the hold it was read under: a read that is told one asks
/// memory again when the scope is free, and so does the next call that
/// takes the scope ([`SpiRuntimeStore::committed_read`]). The answers that
/// need the session's body are in `body`, which a view published while the
/// body was still on the host does not have: a read of one of them then
/// goes on under the scope's lock, and is never told a default in its
/// place.
struct CommittedSession {
    catalog_entry: Result<Option<RuntimeSessionCatalogEntry>, RuntimeStoreError>,
    machine_lifecycle_record: Result<Option<Vec<u8>>, RuntimeStoreError>,
    machine_lifecycle: Result<MachineLifecycleObservation, RuntimeStoreError>,
    body: Option<Arc<CommittedBody>>,
}

impl CommittedSession {
    /// Whether one of memory's reads of the session's status failed when
    /// this view was built.
    fn holds_a_failed_read(&self) -> bool {
        self.catalog_entry.is_err()
            || self.machine_lifecycle_record.is_err()
            || self.machine_lifecycle.is_err()
    }
}

/// The answers of a [`CommittedSession`] that need the session's body in
/// memory.
///
/// It holds no copy of the session's document: `committed_bytes` is the
/// image's own allocation, shared.
struct CommittedBody {
    whole_blob_store_authority: Option<WholeBlobStoreAuthority>,
    session_boundary_authority: Option<RuntimeSessionAuthority>,
    session_resume_observation: RuntimeSessionResumeObservation,
    committed_bytes: Option<(Arc<Vec<u8>>, WholeBlobStoreAuthority)>,
}

/// How a reading call treats its scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Reads the scope's body: loads it first when it is not resident.
    Read,
    /// Reads only pinned entries (always resident): no body load.
    ReadPinned,
}

#[derive(Debug, Default)]
struct MobHostRecords {
    bindings: BTreeMap<String, Vec<u8>>,
    revocations: BTreeMap<String, Vec<u8>>,
}

/// The scoped tool grants in memory: every grant, imported from its head at
/// the open, and the audit log of each subject whose log this process
/// loaded.
#[derive(Debug, Default)]
struct ToolGrantRecords {
    /// Each grant's subject key and stored row, by grant id.
    grants: BTreeMap<String, (String, Vec<u8>)>,
    /// Each loaded subject's audit rows, oldest first: a row's sequence is
    /// its index.
    audit: BTreeMap<String, Vec<Vec<u8>>>,
}

fn lock_tool_grants(
    records: &StdMutex<ToolGrantRecords>,
) -> std::sync::MutexGuard<'_, ToolGrantRecords> {
    records
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One session of a host store realm whose session documents a call could
/// not answer for ([`SpiRuntimeStore::sessions_holding_segments`],
/// [`SpiRuntimeStore::save_session_documents_whole`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionDocumentsRefusal {
    /// The session's runtime.
    pub runtime_id: LogicalRuntimeId,
    /// Why: the refusal of the session's scope, or the failure of its read
    /// or of its save.
    pub cause: String,
}

/// The sessions of a host store realm that hold a session document as
/// segments ([`SpiRuntimeStore::sessions_holding_segments`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SegmentedSessions {
    /// How many sessions hold no segment.
    pub whole: usize,
    /// The sessions that hold a document as segments, in id order.
    pub segmented: Vec<LogicalRuntimeId>,
    /// The sessions the store could not examine, in id order, each with the
    /// cause. Each may hold segments.
    pub unexamined: Vec<SessionDocumentsRefusal>,
    /// The quarantined sessions the store cannot name by their id (the
    /// store name of such a session hashes the id, and no call named it
    /// yet), each by its scope's name. Each may hold segments.
    pub unnamed: Vec<RefusedScope>,
}

impl SegmentedSessions {
    /// Whether no session of the realm holds a document as segments: none
    /// was found, and none was left unexamined.
    #[must_use]
    pub fn is_clear(&self) -> bool {
        self.segmented.is_empty() && self.unexamined.is_empty() && self.unnamed.is_empty()
    }
}

/// What [`SpiRuntimeStore::save_session_documents_whole`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WholeDocumentsReport {
    /// How many sessions held no segment when the call examined them.
    pub whole: usize,
    /// The sessions whose documents the call saved whole, in id order.
    pub saved: Vec<LogicalRuntimeId>,
    /// The sessions the call could not examine or could not save, in id
    /// order, each with the cause. Each may still hold segments.
    pub not_saved: Vec<SessionDocumentsRefusal>,
    /// The quarantined sessions the store cannot name by their id, each by
    /// its scope's name. Each may hold segments.
    pub unnamed: Vec<RefusedScope>,
}

impl WholeDocumentsReport {
    /// Whether no session of the realm holds a document as segments after
    /// the call: it saved every one that did, and left none unexamined.
    #[must_use]
    pub fn is_clear(&self) -> bool {
        self.not_saved.is_empty() && self.unnamed.is_empty()
    }
}

/// What a call over every session found for one of them
/// ([`SpiRuntimeStore::sessions_holding_segments`],
/// [`SpiRuntimeStore::save_session_documents_whole`]).
enum SessionDocuments {
    /// The realm registered the scope and the host holds nothing for it.
    Absent,
    /// It holds no entry of the segmented layout.
    Whole,
    /// It held a manifest or a segment: the listing found it so, and the
    /// call that saves documents whole saved it.
    Segmented,
    /// It could not be examined or saved, with the cause.
    Refused(String),
}

/// A realm has one set of scope cells. Its loaded bits, generation
/// counters and committed views must describe one in-memory image too.
/// Held by the realm, so this must not own a reference back to it.
struct RuntimeRealmImage {
    memory: InMemoryRuntimeStore,
    gate: Arc<RwLock<()>>,
    mob_host: Arc<StdMutex<MobHostRecords>>,
    tool_grants: Arc<StdMutex<ToolGrantRecords>>,
    unfolded_heads: Arc<StdMutex<HashSet<String>>>,
    documents: Arc<SegmentedDocuments>,
}

/// The [`RuntimeStore`] over a host store. See the module documentation.
pub struct SpiRuntimeStore {
    realm: Arc<SpiRealm>,
    memory: InMemoryRuntimeStore,
    /// Shared by single-scope calls, exclusive for cross-scope reads and the
    /// controller custody.
    gate: Arc<RwLock<()>>,
    /// The mob host records; a change lands here only after its batch did,
    /// on the task that committed it.
    mob_host: Arc<StdMutex<MobHostRecords>>,
    /// The scoped tool grants; a change lands here only after its batch did,
    /// on the task that committed it.
    tool_grants: Arc<StdMutex<ToolGrantRecords>>,
    /// Runtimes whose head, as the open found it, pins boot facts written
    /// before the ops lifecycle's work was folded into them
    /// ([`head_predates_ops_fold`]) and whose body is not loaded. The
    /// obligation scan lists them as holding work until their body loads or
    /// their next commit pins the folded form.
    unfolded_heads: Arc<StdMutex<HashSet<String>>>,
    /// How the host asked for session documents to be kept, and the
    /// documents the resident runtimes hold as segments
    /// ([`SegmentedDocuments`]). A runtime's part is read and written under
    /// that runtime's scope lock.
    documents: Arc<SegmentedDocuments>,
    /// Each runtime generation held by this handle or inherited from a
    /// parent handle. The root has none. Deriving a handle for another
    /// runtime cannot erase a stamp. Calls share the map until a caller
    /// opens a generation or takes a view.
    stamps: Arc<BTreeMap<ScopeId, u64>>,
    /// Test support: the calls recorded since
    /// [`Self::record_calls_for_test`], each by its method's name with
    /// whether the session's committed view answered it. `None` while no
    /// row records.
    #[cfg(any(test, feature = "test-support"))]
    recorded_calls: Arc<StdMutex<Option<Vec<(&'static str, bool)>>>>,
    /// Test support: the scopes of the mutating calls whose caller waits for
    /// the call's task ([`Self::armed_callers_for_test`]).
    #[cfg(any(test, feature = "test-support"))]
    armed_callers: Arc<StdMutex<Vec<String>>>,
    /// Test support: while a row holds this for writing, a mutating call
    /// waits right after its arm ([`Self::park_armed_calls_for_test`]).
    #[cfg(any(test, feature = "test-support"))]
    armed_park: Arc<RwLock<()>>,
    /// Test support: the scopes of the mutating calls that stand at that
    /// wait ([`Self::parked_armed_calls_for_test`]).
    #[cfg(any(test, feature = "test-support"))]
    armed_parked: Arc<StdMutex<Vec<String>>>,
}

/// Test support: one entry of a list of scopes, per scope of a mutating
/// call; it leaves the list when it is dropped (its holder ended, or was
/// dropped).
#[cfg(any(test, feature = "test-support"))]
struct ListedScopesForTest {
    list: Arc<StdMutex<Vec<String>>>,
    scopes: Vec<String>,
}

#[cfg(any(test, feature = "test-support"))]
impl ListedScopesForTest {
    fn enter(list: &Arc<StdMutex<Vec<String>>>, scopes: Vec<String>) -> Self {
        list.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(scopes.iter().cloned());
        Self {
            list: Arc::clone(list),
            scopes,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Drop for ListedScopesForTest {
    fn drop(&mut self) {
        let mut list = self
            .list
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for scope in &self.scopes {
            if let Some(index) = list.iter().position(|held| held == scope) {
                list.remove(index);
            }
        }
    }
}

impl std::fmt::Debug for SpiRuntimeStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpiRuntimeStore")
            .field("realm", &self.realm)
            .finish_non_exhaustive()
    }
}

fn lock_records(records: &StdMutex<MobHostRecords>) -> std::sync::MutexGuard<'_, MobHostRecords> {
    records
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn find<'a>(guards: &'a mut [ScopeGuard], id: &ScopeId) -> Result<&'a mut ScopeState, SpiError> {
    guards
        .iter_mut()
        .find(|guard| guard.id() == id)
        .map(|guard| &mut **guard)
        .ok_or_else(|| SpiError::Misuse(format!("{id} is not locked")))
}

/// What a read of one runtime answers, nothing of it installed yet: its
/// pinned entries, and its body when recovery must act on it.
struct RuntimeRead {
    pinned: BTreeMap<String, Arc<Vec<u8>>>,
    /// The body, loaded when recovery must act on the runtime.
    body: Option<BTreeMap<String, Arc<Vec<u8>>>>,
    /// Without a body: whether the head predates the ops fold
    /// ([`head_predates_ops_fold`]).
    unfolded: bool,
}

/// What the open read of one runtime, nothing of it installed yet: its
/// locked scope and what was read of it.
struct RuntimeAtBoot {
    /// The runtime's place in the claim (key order), the order the open
    /// installs the runtimes in.
    index: usize,
    state: ScopeGuard,
    read: RuntimeRead,
}

/// Read one runtime whose scope the caller holds: its pinned entries (a
/// chunked one from the host), and its body when recovery must act on it.
/// Nothing goes to memory and the scope is not marked loaded, so a read that
/// fails or is dropped leaves the scope as it was. `None` for a quarantined
/// runtime: it was quarantined before (the read is skipped), or a read here
/// met a typed conflict and quarantined it; its calls refuse typed.
async fn read_runtime(
    realm: &SpiRealm,
    state: &mut ScopeState,
) -> Result<Option<RuntimeRead>, SpiError> {
    if state.quarantine().is_some() {
        return Ok(None);
    }
    let pinned = match realm.pinned_values(state).await {
        Ok(pinned) => pinned,
        Err(SpiError::ScopeQuarantined { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let (body, unfolded) = if needs_body_at_boot(&pinned)? {
        match realm.load_body(state).await {
            Ok(body) => (Some(body), false),
            Err(SpiError::ScopeQuarantined { .. }) => return Ok(None),
            Err(error) => return Err(error),
        }
    } else {
        (None, head_predates_ops_fold(&pinned)?)
    };
    Ok(Some(RuntimeRead {
        pinned,
        body,
        unfolded,
    }))
}

/// Install in `memory` what was read of one runtime, whose scope the caller
/// holds: its pinned entries, and its body when one was read, which marks
/// the scope loaded. Answers whether the runtime's head stays unfolded (no
/// body was read, and the head predates the ops fold), for the caller's
/// record of such heads.
async fn install_runtime(
    memory: &InMemoryRuntimeStore,
    documents: &SegmentedDocuments,
    state: &mut ScopeState,
    read: RuntimeRead,
) -> Result<bool, SpiError> {
    let scope = TouchScope::Runtime(state.id().key.clone());
    memory
        .journal_import(&scope, &read.pinned)
        .await
        .map_err(memory_error)?;
    let Some(body) = read.body else {
        return Ok(read.unfolded);
    };
    // A document the host holds as segments is whole again before the
    // importer sees it.
    let body = documents.import_body(&state.id().key, body)?;
    memory
        .journal_import(&scope, &body)
        .await
        .map_err(memory_error)?;
    state.mark_loaded();
    Ok(false)
}

/// Read one runtime for the open: lock its scope and read it
/// ([`read_runtime`]). The scope stays locked across the host reads, as
/// every call's does; no read here waits for another lock while it holds
/// it. The cell is locked directly and its guard is dropped where the open
/// drops it: the store does not exist yet, so no call can be queued for the
/// scope. `None` for a quarantined runtime: the open's listing quarantined
/// it, or a read here did; the open goes on.
async fn read_runtime_at_boot(
    realm: &SpiRealm,
    index: usize,
    cell: Arc<ScopeCell>,
) -> Result<Option<RuntimeAtBoot>, SpiError> {
    let mut state = cell.lock_owned().await;
    let read = read_runtime(realm, &mut state).await?;
    Ok(read.map(|read| RuntimeAtBoot { index, state, read }))
}

/// The pinned entries of a realm record scope the open imports: `None` for
/// a quarantined one (the open's listing quarantined it, or this read met a
/// typed conflict), which every call naming it refuses typed.
async fn record_at_boot(
    realm: &SpiRealm,
    state: &mut ScopeState,
) -> Result<Option<BTreeMap<String, Arc<Vec<u8>>>>, SpiError> {
    if state.quarantine().is_some() {
        return Ok(None);
    }
    match realm.pinned_values(state).await {
        Ok(pinned) => Ok(Some(pinned)),
        Err(SpiError::ScopeQuarantined { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

impl SpiRuntimeStore {
    /// Open the runtime store over a realm: claim its families, import every
    /// realm record and every runtime's pinned entries, and load the bodies
    /// recovery must act on. Every other body loads on first use.
    /// Further opens on the same realm share the import and its gate.
    /// Each open returns a root handle with no generation stamps.
    ///
    /// The runtimes are read from the host up to 16 at once (their head
    /// entries kept as chunks, and the bodies recovery must act on); one
    /// runtime's reads stay in order. Nothing is installed until every read
    /// succeeded, so a failed read fails the open with no runtime installed.
    ///
    /// A quarantined scope (the store reports a conflict for it) is skipped
    /// before it is read, and one whose read here answers a typed conflict
    /// is quarantined and skipped: nothing of it is installed, every call
    /// naming it refuses typed, and the open goes on.
    ///
    /// # Errors
    /// Host failures and data that does not decode.
    pub async fn open(realm: Arc<SpiRealm>) -> Result<Self, SpiError> {
        let documents = SegmentedDocuments::new(realm.session_document_layout());
        Self::open_with(realm, documents).await
    }

    /// Test support: [`Self::open`] without the layer that keeps session
    /// documents as segments, as a release that has none opens a realm. A
    /// body reaches the importer as the host holds it, and a save writes
    /// what the call exported.
    #[cfg(test)]
    pub(super) async fn open_as_release_without_segments(
        realm: Arc<SpiRealm>,
    ) -> Result<Self, SpiError> {
        Self::open_with(realm, SegmentedDocuments::absent_for_test()).await
    }

    async fn open_with(
        realm: Arc<SpiRealm>,
        documents: SegmentedDocuments,
    ) -> Result<Self, SpiError> {
        realm.check_realm()?;
        // Reserve the slot before doing host I/O. Import outside the
        // extension map lock so other adapter families can still open.
        // A failed or cancelled import leaves the slot free for retry.
        let slot = realm
            .extension(|| async {
                Ok::<_, SpiError>(tokio::sync::OnceCell::<RuntimeRealmImage>::new())
            })
            .await?;
        let image = slot
            .get_or_try_init(|| Self::import_image(&realm, documents))
            .await?;
        realm.check_realm()?;
        Ok(Self {
            realm,
            memory: image.memory.clone(),
            gate: Arc::clone(&image.gate),
            mob_host: Arc::clone(&image.mob_host),
            tool_grants: Arc::clone(&image.tool_grants),
            unfolded_heads: Arc::clone(&image.unfolded_heads),
            documents: Arc::clone(&image.documents),
            stamps: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            recorded_calls: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            armed_callers: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            armed_park: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            armed_parked: Arc::default(),
        })
    }

    async fn import_image(
        realm: &SpiRealm,
        documents: SegmentedDocuments,
    ) -> Result<RuntimeRealmImage, SpiError> {
        let memory = InMemoryRuntimeStore::new_journaled();
        // The open locks the cells of the families it claims directly, here
        // and in `read_runtime_at_boot`, and drops each guard where it
        // stands. No call can name these scopes before the store exists, so
        // none is queued for them and none of these drops hands a scope on
        // (see `super::handoff`).
        for cell in realm.claim(KEY_BINDING_FAMILY)? {
            let mut state = cell.lock().await;
            let Some(pinned) = record_at_boot(realm, &mut state).await? else {
                continue;
            };
            let (owner, key) = split_binding_key(&state.id().key)?;
            memory
                .journal_import(&TouchScope::KeyBinding { owner, key }, &pinned)
                .await
                .map_err(memory_error)?;
        }
        for cell in realm.claim(MEMBER_HIGH_WATER_FAMILY)? {
            let mut state = cell.lock().await;
            let Some(pinned) = record_at_boot(realm, &mut state).await? else {
                continue;
            };
            memory
                .journal_import(
                    &TouchScope::MemberHighWater(state.id().key.clone()),
                    &pinned,
                )
                .await
                .map_err(memory_error)?;
        }
        let mut records = MobHostRecords::default();
        for (family, map) in [
            (MOB_HOST_BINDING_FAMILY, &mut records.bindings),
            (MOB_HOST_REVOCATION_FAMILY, &mut records.revocations),
        ] {
            for cell in realm.claim(family)? {
                let mut state = cell.lock().await;
                let Some(pinned) = record_at_boot(realm, &mut state).await? else {
                    continue;
                };
                if let Some(value) = pinned.get(RECORD_ENTRY) {
                    map.insert(state.id().key.clone(), Vec::clone(value));
                }
            }
        }
        // Every grant's head is in the listing the realm already read; only a
        // chunked row is read from the host. The audit logs load on first
        // use.
        let mut tool_grants = ToolGrantRecords::default();
        for cell in realm.claim(TOOL_GRANT_FAMILY)? {
            let mut state = cell.lock().await;
            let Some(pinned) = record_at_boot(realm, &mut state).await? else {
                continue;
            };
            match (
                pinned.get(RECORD_ENTRY),
                pinned.get(TOOL_GRANT_SUBJECT_ENTRY),
            ) {
                (Some(record), Some(subject)) => {
                    let subject = String::from_utf8(Vec::clone(subject)).map_err(|_| {
                        SpiError::Corrupt(format!(
                            "{} names a subject that is not UTF-8",
                            state.id()
                        ))
                    })?;
                    tool_grants
                        .grants
                        .insert(state.id().key.clone(), (subject, Vec::clone(record)));
                }
                _ => {
                    return Err(SpiError::Corrupt(format!(
                        "{} lacks its row or its subject",
                        state.id()
                    )));
                }
            }
        }
        realm.claim(TOOL_GRANT_AUDIT_FAMILY)?;
        let mut unfolded_heads = HashSet::new();
        // The runtimes are read up to BOOT_LOAD_CONCURRENCY at once, each
        // holding only its own scope's lock. Nothing is installed until every
        // read succeeded: the first failure fails the open, with no runtime
        // in memory and no scope marked loaded. The runtimes are then
        // installed one by one in key order, as a serial open installed them.
        let reads = realm
            .claim(RUNTIME_FAMILY)?
            .into_iter()
            .enumerate()
            .map(move |(index, cell)| read_runtime_at_boot(realm, index, cell));
        let mut runtimes: Vec<RuntimeAtBoot> = futures::stream::iter(reads)
            .buffer_unordered(BOOT_LOAD_CONCURRENCY)
            .try_filter_map(|runtime| async move { Ok(runtime) })
            .try_collect()
            .await?;
        runtimes.sort_unstable_by_key(|runtime| runtime.index);
        for RuntimeAtBoot {
            mut state, read, ..
        } in runtimes
        {
            if install_runtime(&memory, &documents, &mut state, read).await? {
                unfolded_heads.insert(state.id().key.clone());
            }
        }
        // No session gets a committed view here: the open does nothing per
        // session beyond what memory needs. A session's first view is built
        // by the first read or call that names it
        // ([`Self::committed_read`], [`Self::locked`]).
        Ok(RuntimeRealmImage {
            memory,
            gate: Arc::new(RwLock::new(())),
            mob_host: Arc::new(StdMutex::new(records)),
            tool_grants: Arc::new(StdMutex::new(tool_grants)),
            unfolded_heads: Arc::new(StdMutex::new(unfolded_heads)),
            documents: Arc::new(documents),
        })
    }

    /// Test support: until the answer is dropped, a mutating call of this
    /// store waits right after its arm, before its in-memory step: where
    /// it would wait for the in-memory image's lock behind another
    /// writer. Reads pass.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn park_armed_calls_for_test(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        Arc::clone(&self.armed_park).write_owned().await
    }

    /// Test support: advance the writer generation of `runtime_id`'s scope
    /// under the scope's lock, as a recovery of that scope does, and change
    /// nothing else. Every handle stamped for the runtime before this call
    /// is refused from here on. A scope the store refuses is refused here
    /// too.
    #[doc(hidden)]
    #[cfg(any(test, feature = "test-support"))]
    pub async fn advance_runtime_generation_for_test(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        let id = runtime_id_scope(runtime_id);
        let mut scopes = self
            .locked(
                "advance_runtime_generation_for_test",
                std::slice::from_ref(&id),
                false,
                false,
            )
            .await?;
        let state = find(scopes.guards_mut(), &id).map_err(SpiError::into_read)?;
        self.realm.advance_generation(state);
        Ok(())
    }

    /// Test support: the scopes of the mutating calls whose caller waits
    /// for the call's task, which arms the scopes first thing, one entry
    /// per call and scope. A caller leaves when its call answers or its
    /// future is dropped; the task goes on either way.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn armed_callers_for_test(&self) -> Vec<String> {
        self.armed_callers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Test support: the scopes of the mutating calls that stand at the
    /// wait of [`Self::park_armed_calls_for_test`], after their arm, one
    /// entry per call and scope. A call leaves when its wait ends or the
    /// call is dropped there.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn parked_armed_calls_for_test(&self) -> Vec<String> {
        self.armed_parked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Test support: start a record of the calls of this store that name
    /// sessions, each by its method's name with whether the session's
    /// committed view answered it. A call that takes its scopes, or the
    /// store's gate whole, is recorded when it starts, so one that waits is
    /// in the record too. An earlier record is dropped.
    #[cfg(any(test, feature = "test-support"))]
    pub fn record_calls_for_test(&self) {
        *self
            .recorded_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Vec::new());
    }

    /// Test support: the calls recorded since
    /// [`Self::record_calls_for_test`], in the order they started: each
    /// method's name, and whether the session's committed view answered it.
    /// Ends the record.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn recorded_calls_for_test(&self) -> Vec<(&'static str, bool)> {
        self.recorded_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or_default()
    }

    /// Test support: add one call to the record, when a row keeps one.
    #[cfg(any(test, feature = "test-support"))]
    fn record_call_for_test(&self, name: &'static str, from_committed_view: bool) {
        if let Some(calls) = self
            .recorded_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            calls.push((name, from_committed_view));
        }
    }

    /// The realm this store commits through.
    #[must_use]
    pub fn realm(&self) -> &Arc<SpiRealm> {
        &self.realm
    }

    /// The sessions of this realm that hold a session document as segments
    /// (`SessionDocumentLayout::Segmented`): what a release without the
    /// segmented layout cannot read. Nothing is written.
    ///
    /// Every session the realm lists is examined, archived, retired and
    /// destroyed ones included, up to 16 at once. A session whose body is in
    /// memory answers from memory. For any other the store reads the
    /// session's journal rows, with the chunks its rows spilled to, and the
    /// chunk of no entry: a whole document above the inline limit is such an
    /// entry and is not read (a smaller one is in the rows). So the first
    /// call after a restart reads the rows of every session at rest. The
    /// rows of a session that holds segments carry the segments, so
    /// examining it reads about what a load of it reads, and every call
    /// reads them again while the session is at rest and holds segments. A
    /// session found without segments is remembered until its body loads, so
    /// a later call does not read it again.
    ///
    /// A session the store refuses (poisoned or quarantined), or whose rows
    /// do not read, is answered in [`SegmentedSessions::unexamined`] with
    /// the cause, never left out: it may hold segments.
    ///
    /// # Errors
    /// A realm that refuses every call.
    pub async fn sessions_holding_segments(&self) -> Result<SegmentedSessions, RuntimeStoreError> {
        self.realm.check_realm().map_err(SpiError::into_read)?;
        let (ids, unnamed) = self.session_scopes();
        let mut answers: Vec<(String, SessionDocuments)> = futures::stream::iter(
            ids.into_iter()
                .map(|id| self.examine_session("sessions_holding_segments", id)),
        )
        .buffer_unordered(BOOT_LOAD_CONCURRENCY)
        .try_collect()
        .await?;
        answers.sort_by(|left, right| left.0.cmp(&right.0));
        let mut found = SegmentedSessions {
            unnamed,
            ..SegmentedSessions::default()
        };
        for (runtime_id, held) in answers {
            match held {
                SessionDocuments::Absent => {}
                SessionDocuments::Whole => found.whole += 1,
                SessionDocuments::Segmented => {
                    found.segmented.push(LogicalRuntimeId::new(runtime_id));
                }
                SessionDocuments::Refused(cause) => {
                    found.unexamined.push(SessionDocumentsRefusal {
                        runtime_id: LogicalRuntimeId::new(runtime_id),
                        cause,
                    });
                }
            }
        }
        Ok(found)
    }

    /// Save whole every session document this realm holds as segments, so
    /// that a release without the segmented layout reads the realm again.
    ///
    /// Call it on a store whose host no longer declares
    /// `SessionDocumentLayout::Segmented`. While the host declares it the
    /// call is refused and writes nothing: the next save would cut the
    /// documents again. Nothing calls it at an open; the host does, before
    /// it goes back to such a release.
    ///
    /// Every session the realm lists is examined as
    /// [`Self::sessions_holding_segments`] examines it, archived, retired and
    /// destroyed ones included. For each that holds segments the store loads
    /// the session's body once and commits its documents whole in one batch
    /// (after the chunk batches of a document above the inline limit). The
    /// batch is a checkpoint of the session's journal: it starts the
    /// session's rows over, so the manifests, the segments and every row
    /// that carried one leave the host with it, and the host holds the
    /// session in one form or the other, never between. A session in the
    /// middle of a run is saved like any other: the call waits for the
    /// session's lock as a save does and changes no document's bytes.
    ///
    /// After the call, memory holds the documents of every session it saved
    /// that is not archived, as after any call on them; an archived
    /// session's body leaves memory again once its batch landed, and a
    /// session found without segments is not loaded at all. A process ended
    /// for lack of memory during the call loses nothing: each session is
    /// saved in one batch, and the next call saves what is left.
    ///
    /// The answer names the sessions the call saved and the ones it could
    /// not save, each with the cause. A session whose document does not hold
    /// together is named and left as it is, and its scope is not poisoned.
    /// A session whose batch did not land refuses every call until the realm
    /// is reopened, as after any batch that did not land, and while it
    /// refuses so do the reads that answer for every session (the session
    /// listing, the delivery authority listing, the controller custody): the
    /// host makes this call when the process can be restarted. The call can
    /// be made again at any time, in this process or after a restart: it
    /// examines every session again and saves what still holds segments.
    ///
    /// # Errors
    /// A host that still declares the segmented layout, a realm that
    /// refuses every call, and a writer that cannot write now.
    pub async fn save_session_documents_whole(
        &self,
    ) -> Result<WholeDocumentsReport, RuntimeStoreError> {
        self.realm.check_realm().map_err(SpiError::into_write)?;
        if self.documents.segmented() {
            return Err(SpiError::Misuse(
                "the host declares segmented session documents: withdraw the declaration and \
                 reopen the realm before its documents are saved whole"
                    .into(),
            )
            .into_write());
        }
        let (ids, unnamed) = self.session_scopes();
        let mut answers: Vec<(String, SessionDocuments)> = futures::stream::iter(
            ids.into_iter()
                .map(|id| self.save_session_whole("save_session_documents_whole", id)),
        )
        .buffer_unordered(BOOT_LOAD_CONCURRENCY)
        .try_collect()
        .await?;
        answers.sort_by(|left, right| left.0.cmp(&right.0));
        let mut report = WholeDocumentsReport {
            unnamed,
            ..WholeDocumentsReport::default()
        };
        for (runtime_id, held) in answers {
            match held {
                SessionDocuments::Absent => {}
                SessionDocuments::Whole => report.whole += 1,
                SessionDocuments::Segmented => {
                    report.saved.push(LogicalRuntimeId::new(runtime_id));
                }
                SessionDocuments::Refused(cause) => {
                    report.not_saved.push(SessionDocumentsRefusal {
                        runtime_id: LogicalRuntimeId::new(runtime_id),
                        cause,
                    });
                }
            }
        }
        Ok(report)
    }

    /// The runtime scopes a call over every session visits, in id order:
    /// every scope the realm registered, and every one it refuses and can
    /// name (a scope quarantined at the open has no cell until a call names
    /// it). With them, the quarantined ones the realm cannot name.
    fn session_scopes(&self) -> (Vec<ScopeId>, Vec<RefusedScope>) {
        let (refused, unnamed) = self.realm.refused_scopes_of(RUNTIME_FAMILY);
        let ids: std::collections::BTreeSet<ScopeId> = self
            .realm
            .ids_of(RUNTIME_FAMILY)
            .into_iter()
            .chain(refused.into_iter().map(|(id, _)| id))
            .collect();
        (ids.into_iter().collect(), unnamed)
    }

    /// Lock one session's scope for a call over every session, without
    /// loading its body. The inner `Err` is the cause the call names the
    /// session with: its scope refuses. The outer one fails the whole call:
    /// the realm refuses, or the writer cannot write now. `name` is the
    /// calling method's, as for [`Self::call`].
    async fn lock_session(
        &self,
        name: &'static str,
        id: &ScopeId,
        mutate: bool,
    ) -> Result<Result<ArmedScopes, String>, RuntimeStoreError> {
        match self
            .locked(name, std::slice::from_ref(id), mutate, false)
            .await
        {
            Ok(scopes) => Ok(Ok(scopes)),
            Err(error @ RuntimeStoreError::ScopeRefused { .. }) => Ok(Err(error.to_string())),
            Err(error) => Err(error),
        }
    }

    /// What a call over every session answers for a session after a failure
    /// met under the session's lock: the failure as the cause. A realm that
    /// refuses every call fails the whole call instead.
    fn session_refusal(
        &self,
        error: &SpiError,
        mutate: bool,
    ) -> Result<SessionDocuments, RuntimeStoreError> {
        match self.realm.check_realm() {
            Ok(()) => Ok(SessionDocuments::Refused(error.to_string())),
            Err(realm) if mutate => Err(realm.into_write()),
            Err(realm) => Err(realm.into_read()),
        }
    }

    /// Whether the locked scope of a runtime holds an entry of the segmented
    /// layout, reading no more than its rows. A body in memory answers from
    /// the scope's state. A scope found without such an entry since its body
    /// last left memory is not read again. Any other has its rows folded,
    /// and the fold comes back when it found such an entry, for a caller
    /// that goes on to load the body.
    async fn segments_held(
        &self,
        state: &mut ScopeState,
    ) -> Result<(bool, Option<FoldedRows>), SpiError> {
        if state.is_loaded() {
            return Ok((SegmentedDocuments::held_in(state), None));
        }
        if self.documents.found_whole(&state.id().key) {
            return Ok((false, None));
        }
        let rows = self.realm.fold_rows_of(state).await?;
        if rows.entry_keys().any(segments::is_segment_entry) {
            return Ok((true, Some(rows)));
        }
        self.documents.note_whole(&state.id().key);
        Ok((false, None))
    }

    /// One session of [`Self::sessions_holding_segments`]: what its scope
    /// holds, with its runtime id. `name` is the calling method's, as for
    /// [`Self::call`].
    async fn examine_session(
        &self,
        name: &'static str,
        id: ScopeId,
    ) -> Result<(String, SessionDocuments), RuntimeStoreError> {
        let mut scopes = match self.lock_session(name, &id, false).await? {
            Ok(scopes) => scopes,
            Err(cause) => return Ok((id.key, SessionDocuments::Refused(cause))),
        };
        let state = find(scopes.guards_mut(), &id).map_err(SpiError::into_read)?;
        let held = if state.exists() {
            match self.segments_held(state).await {
                Ok((true, _)) => SessionDocuments::Segmented,
                Ok((false, _)) => SessionDocuments::Whole,
                Err(error) => self.session_refusal(&error, false)?,
            }
        } else {
            SessionDocuments::Absent
        };
        Ok((id.key, held))
    }

    /// One session of [`Self::save_session_documents_whole`]: its documents
    /// saved whole when its scope holds an entry of the segmented layout,
    /// with its runtime id. `name` is the calling method's, as for
    /// [`Self::call`].
    async fn save_session_whole(
        &self,
        name: &'static str,
        id: ScopeId,
    ) -> Result<(String, SessionDocuments), RuntimeStoreError> {
        let mut scopes = match self.lock_session(name, &id, true).await? {
            Ok(scopes) => scopes,
            Err(cause) => return Ok((id.key, SessionDocuments::Refused(cause))),
        };
        let state = find(scopes.guards_mut(), &id).map_err(SpiError::into_write)?;
        if !state.exists() {
            return Ok((id.key, SessionDocuments::Absent));
        }
        let rows = match self.segments_held(state).await {
            Ok((true, rows)) => rows,
            Ok((false, _)) => return Ok((id.key, SessionDocuments::Whole)),
            Err(error) => {
                let refusal = self.session_refusal(&error, true)?;
                return Ok((id.key, refusal));
            }
        };
        let held = match self.save_whole(scopes, &id, rows).await {
            Ok(()) => SessionDocuments::Segmented,
            Err(error) => self.session_refusal(&error, true)?,
        };
        Ok((id.key, held))
    }

    /// Save whole the documents of the runtime whose scope `scopes` holds
    /// locked: load its body when it is not in memory (`rows` is the fold
    /// that found its segments), then commit the scope's complete image,
    /// which names both documents whole, as a checkpoint of its journal. The
    /// batch starts the scope's rows over with that image and drops every
    /// earlier row, so no manifest, no segment and no row that carried one
    /// is left. An archived runtime's body leaves memory again once the
    /// batch landed.
    async fn save_whole(
        &self,
        mut scopes: ArmedScopes,
        id: &ScopeId,
        rows: Option<FoldedRows>,
    ) -> Result<(), SpiError> {
        let scope = TouchScope::Runtime(id.key.clone());
        if let Some(rows) = rows {
            let state = find(scopes.guards_mut(), id)?;
            let body = self.realm.load_folded(state, rows).await?;
            self.install_body(state, &scope, body).await?;
            // The body is in memory and nothing has changed it: the view
            // of the session's status alone gives way to the full one
            // before the batch is sent, so that a read of the document does
            // not wait for the batch.
            self.publish_committed_session(state).await;
        }
        let image = self
            .memory
            .journal_export_full(&scope)
            .await
            .map_err(memory_error)?;
        // From the export on, this adapter's record names no manifest for
        // the runtime while the host still holds them. The scopes are armed,
        // so a call dropped before its batch settled poisons the scope, and
        // the commit runs on a task that owns them.
        scopes.arm();
        let image = match self.documents.export_image(&id.key, image) {
            Ok(image) => image,
            Err(error) => {
                scopes.disarm();
                return Err(error);
            }
        };
        find(scopes.guards_mut(), id)?.checkpoint_at_next_commit();
        let mut scopes = scopes
            .commit_detached(vec![(0, ScopeDelta::Full(image))])
            .await?;
        let state = find(scopes.guards_mut(), id)?;
        self.evict_if_archived_idle(state, &id.key).await;
        // The batch was adopted, which took the session's committed view
        // out: memory is the committed state again, and it is published
        // before the scope is let go.
        self.publish_committed_session(state).await;
        Ok(())
    }

    /// An archived runtime with nothing left for recovery leaves memory
    /// once its last batch is durable: its body is dropped and its scope is
    /// unloaded. Its committed view goes with the body; the caller publishes
    /// the view of its status alone before it lets the scope go.
    async fn evict_if_archived_idle(&self, state: &mut ScopeState, runtime_id: &str) {
        if state.is_loaded() && self.memory.journal_archived_idle(runtime_id).await {
            // Memory lets the body go: no reader is told the session's
            // document from it any more.
            self.realm.withdraw_committed_view(state);
            self.memory.journal_evict_body(runtime_id).await;
            self.documents.forget(runtime_id);
            state.unload();
        }
    }

    /// Drop what this process holds for the runtime of `state`'s scope and
    /// take what the host holds for it, as the open takes a runtime: its
    /// pinned entries, and its body when recovery must act on it. `state`,
    /// whose lock the caller holds, is not changed: the answer is the
    /// scope's state as the host holds it, for the caller to put in its
    /// place.
    ///
    /// Every host read comes first, and nothing in memory changes before
    /// the last of them answered: a read that fails, or a caller that gives
    /// up while one is with the host, leaves memory as it was. From the
    /// eviction on nothing waits for the host. What was read can still fail
    /// to import after the eviction: memory then holds what was imported
    /// before the failure and nothing of the runtime's earlier image. The
    /// caller leaves the scope poisoned, so neither is served.
    ///
    /// The reads classify nothing and delete nothing
    /// ([`SpiRealm::reread_pinned_values`], [`SpiRealm::reread_body`]): the
    /// scope is poisoned while they run, and what the realm knows of it
    /// stays as it is whatever they meet.
    ///
    /// No committed view is withdrawn before memory changes, as an eviction
    /// of a usable scope withdraws one ([`Self::evict_if_archived_idle`]): a
    /// poisoned scope has none. The poison took it out, and none is
    /// published for a scope that refuses its calls.
    async fn reimport_runtime(&self, state: &ScopeState) -> Result<ScopeState, SpiError> {
        let runtime_id = state.id().key.clone();
        let mut fresh = self.realm.reread_scope(state).await?;
        let pinned = self.realm.reread_pinned_values(&fresh).await?;
        let (body, unfolded) = if needs_body_at_boot(&pinned)? {
            (Some(self.realm.reread_body(&mut fresh).await?), false)
        } else {
            (None, head_predates_ops_fold(&pinned)?)
        };
        let read = RuntimeRead {
            pinned,
            body,
            unfolded,
        };
        self.memory.journal_evict_runtime(&runtime_id).await;
        self.documents.forget(&runtime_id);
        let unfolded = install_runtime(&self.memory, &self.documents, &mut fresh, read).await?;
        let mut heads = self
            .unfolded_heads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if unfolded {
            heads.insert(runtime_id);
        } else {
            heads.remove(&runtime_id);
        }
        drop(heads);
        Ok(fresh)
    }

    /// Recover the poisoned scope `state` of a runtime, whose lock the
    /// caller holds: serve the runtime from what the store holds for it.
    ///
    /// In this order. The writer fence is asked first, on a copy, whether
    /// it recovers the scope: when it does not, nothing is read. Then what
    /// the store holds for the runtime is read and put in place of what the
    /// process holds ([`Self::reimport_runtime`]), with the scope still
    /// refusing every call. The fence's own step comes last
    /// ([`SpiRealm::recover_scope`]): it lifts the poison and advances the
    /// scope's writer generation, or refuses, and then the scope still
    /// refuses and the process holds for it what the store holds.
    ///
    /// A read of the session waits for the store's answers to none of
    /// this. Until the fence's step the scope refuses, and a read that
    /// finds it taken answers that refusal from the realm's record
    /// ([`Self::committed_read`]). Once the fence's step has made the scope
    /// usable, the recovery publishes the session's view before it asks the
    /// host for anything else: a read that falls between the two waits for
    /// memory's reads of that publish and for nothing of the host. Memory
    /// is then what the store holds, which is the session's committed
    /// state, and the chunks no row references are deleted after the
    /// publish.
    ///
    /// # Errors
    /// The scope's refusal (or the realm's) whenever the scope is not
    /// recovered. A failed read of the store and a failed import of what was
    /// read are among them, and are logged: the scope keeps its first cause,
    /// nothing is remembered of the attempt, and the next call that needs
    /// the scope reads the store again.
    async fn recover_runtime(&self, state: &mut ScopeState) -> Result<(), SpiError> {
        self.realm.check_recoverable(state)?;
        let fresh = match self.reimport_runtime(state).await {
            Ok(fresh) => fresh,
            Err(error) => {
                tracing::warn!(
                    scope = %state.id(),
                    %error,
                    "host store scope not recovered: what the store holds for it could not be \
                     taken; it stays refused"
                );
                return Err(self.realm.check_scope(state).err().unwrap_or(error));
            }
        };
        if let Err(refusal) = self.realm.recover_scope(state, fresh) {
            tracing::warn!(
                scope = %state.id(),
                "host store scope not recovered: the writer fence no longer recovers it (its \
                 writer stopped, or the realm was lost, while the store was read); it stays \
                 refused"
            );
            return Err(refusal);
        }
        // The scope is served again and nothing has changed memory since it
        // took what the store holds: the session's view is published before
        // this call waits for the store once more.
        self.publish_committed_session(state).await;
        // As a body load does once its rows are folded, now that the scope
        // is served.
        self.realm.collect_unreferenced_chunks(state).await;
        Ok(())
    }

    /// Whether this handle is stamped with a writer generation of the
    /// scope `id`.
    fn is_stamped_for(&self, id: &ScopeId) -> bool {
        self.stamps.contains_key(id)
    }

    /// Recover the scope `state`, which this call has just taken, when it
    /// is a runtime's poisoned scope ([`Self::recover_runtime`]). Any call
    /// that needs a runtime's scope recovers it this way once the scope's
    /// writer holds its fence again, a read included: no caller has to open
    /// a generation first. The rule is the recovery's own, whoever starts
    /// it, and the writer fence is asked before anything is read: a scope
    /// the fence does not recover costs this call nothing. A scope the
    /// fence would recover costs this call the recovery's reads of the
    /// store, also when one of them fails or what they answered does not
    /// import.
    ///
    /// Whatever the outcome, the caller's own check of the scope decides
    /// what the call answers: a scope that was not recovered refuses as
    /// before.
    ///
    /// A handle stamped for this scope recovers nothing. What its holder
    /// built from the store is from before the interruption, and a recovery
    /// would refuse the handle's own call, which names an earlier
    /// generation from then on. Its calls are refused as before, and its
    /// holder opens a generation again, which recovers the scope
    /// ([`RuntimeStore::open_runtime_generation`]).
    async fn recover_at_the_take(&self, state: &mut ScopeState) {
        if state.poison().is_none() || state.id().family.tag != RUNTIME_FAMILY.tag {
            return;
        }
        if self.is_stamped_for(state.id()) {
            return;
        }
        // A scope that is not recovered answers its refusal at the caller's
        // check, made next.
        let _ = self.recover_runtime(state).await;
    }

    /// [`Self::recover_at_the_take`] for a read of a session's committed
    /// state, which takes no scope while a view answers and answers a
    /// refused scope's refusal without taking it ([`Self::committed_read`]).
    /// When the writer fence would recover the scope `id` now, the read
    /// takes a share of the store's gate and the scope, each only if it is
    /// free at once, and recovers the scope under them.
    ///
    /// The read joins no queue for this. A poisoned scope is held across a
    /// wait only by a call that recovers it, and a gate with no free share
    /// has a read across the scopes on it or waiting for it: either way
    /// this read goes on, answers the scope's refusal at once as before,
    /// and a later call recovers the scope. So one read waits for the
    /// store's answers to a recovery, the one that started it, and every
    /// other read of the session answers the refusal meanwhile.
    ///
    /// Each try goes through the realm's hand-over record, as a call's take
    /// does. A try that is refused is counted in the record as queued until
    /// it is dropped, which is at once and before this function waits for
    /// anything: it is a place in the record's count for that instant and
    /// never a place in the lock's own queue, so nothing is handed to it
    /// and no wait is left behind.
    ///
    /// The share of the gate is needed because a recovery changes memory,
    /// which a read across the scopes reads with the gate whole. Such a
    /// read therefore waits for the store's answers to this recovery, as it
    /// waits behind any call that holds a share across a store call. The
    /// share is let go through the record on every way out, with the scope
    /// when the read took it: it is wrapped before the scope is tried.
    async fn recover_for_a_read(&self, name: &'static str, id: &ScopeId) {
        if self.is_stamped_for(id) || !self.realm.recovers_now(id) {
            return;
        }
        let gate = match self.realm.handoff().try_or_queue(
            || Arc::clone(&self.gate).try_read_owned().ok(),
            || LockKey::gate(&self.gate),
        ) {
            Ok(share) => share,
            Err(queued) => {
                // Dropped at once, which takes it out of the record's
                // count: this read waits in no queue.
                drop(queued);
                return;
            }
        };
        // From here the share is let go through the record, as every share
        // a call holds, whether or not the scope is taken next. Nothing is
        // armed: a read dropped here leaves the scope refused, as a dropped
        // recovery does.
        let mut scopes = ArmedScopes::new(Arc::clone(&self.realm), Vec::new()).hold(gate);
        let cell = self.realm.cell(id);
        match self
            .realm
            .handoff()
            .try_or_queue_scope(id, &cell, Some(name))
        {
            Ok(guard) => scopes.hold_scope(guard),
            Err(refused) => {
                drop(refused);
                return;
            }
        }
        if let Some(state) = scopes.guards_mut().last_mut() {
            self.recover_at_the_take(state).await;
        }
    }

    /// Before a read across the scopes of `families` takes the gate whole:
    /// recover every poisoned runtime scope the writer fence recovers now,
    /// each as a call that takes it does ([`Self::locked`]). Such a read is
    /// refused for every runtime while one runtime scope refuses, so it is
    /// a call that needs each of them. A scope that is not recovered stays
    /// refused, and the read's own check then refuses the read as before.
    async fn recover_refused_runtimes(&self, name: &'static str, families: &[ScopeFamily]) {
        if !families.contains(&RUNTIME_FAMILY) {
            return;
        }
        for poisoned in self.realm.poisoned_scopes_of(RUNTIME_FAMILY) {
            if !self.realm.recovers_now(&poisoned.id) {
                continue;
            }
            // The take recovers the scope; nothing is read under it here.
            let _taken = self
                .locked(name, std::slice::from_ref(&poisoned.id), false, false)
                .await;
        }
    }

    /// This store's handles for a task of its own: the same realm, memory,
    /// gate and records.
    fn handles(&self) -> Self {
        Self {
            realm: Arc::clone(&self.realm),
            memory: self.memory.clone(),
            gate: Arc::clone(&self.gate),
            mob_host: Arc::clone(&self.mob_host),
            tool_grants: Arc::clone(&self.tool_grants),
            unfolded_heads: Arc::clone(&self.unfolded_heads),
            documents: Arc::clone(&self.documents),
            stamps: Arc::clone(&self.stamps),
            #[cfg(any(test, feature = "test-support"))]
            recorded_calls: Arc::clone(&self.recorded_calls),
            #[cfg(any(test, feature = "test-support"))]
            armed_callers: Arc::clone(&self.armed_callers),
            #[cfg(any(test, feature = "test-support"))]
            armed_park: Arc::clone(&self.armed_park),
            #[cfg(any(test, feature = "test-support"))]
            armed_parked: Arc::clone(&self.armed_parked),
        }
    }

    /// Refuse a call that names the scope this handle is stamped for once
    /// that scope's writer generation advanced. The caller holds the scope's
    /// lock, under which a generation advances, so a call either passes
    /// before the advance or is refused after it. A handle without a stamp,
    /// and a call for any other scope, pass.
    fn check_stamp(&self, state: &ScopeState) -> Result<(), SpiError> {
        match self.stamps.get(state.id()) {
            Some(held) => self.realm.check_generation(state, *held),
            None => Ok(()),
        }
    }

    /// [`Self::check_stamp`] for a read that names the scope `id` and does
    /// not take it ([`Self::told_by_the_view`]). The generation is read
    /// without the scope's lock, as
    /// [`RuntimeStore::refuses_runtime_until_reopen`] reads it: it only
    /// advances, so a handle that is refused here stays refused.
    fn check_stamp_of(&self, id: &ScopeId) -> Result<(), SpiError> {
        match self.stamps.get(id) {
            Some(held) => self.realm.check_generation_of(id, *held),
            None => Ok(()),
        }
    }

    /// A handle on this store stamped with `generation` of the scope `id`.
    fn stamped(&self, id: ScopeId, generation: u64) -> Arc<dyn RuntimeStore> {
        let mut handle = self.handles();
        Arc::make_mut(&mut handle.stamps).insert(id, generation);
        Arc::new(handle)
    }

    /// Lock `ids` for one call: the gate shared, the self-fence (for a
    /// change, again after the lock waits), the locks, the poison checks,
    /// and each scope's body loaded when `bodies` asks. The gate travels
    /// with the scopes. Nothing is armed yet: dropping this future, or its
    /// answer, changes nothing. `holder` is the name a call that waits for
    /// one of these scopes is told.
    ///
    /// A handle stamped with a writer generation is checked here too, under
    /// the scope's lock ([`Self::check_stamp`]).
    ///
    /// A runtime's poisoned scope that the writer fence recovers now is
    /// recovered here, by the call that took it, before the poison checks
    /// decide what the call answers ([`Self::recover_at_the_take`]).
    ///
    /// This is the one way a store call takes a session's scope and keeps
    /// it across a wait, and it publishes the session's status as soon as it
    /// has the scope ([`Self::publish_committed_session`]): a read of that
    /// status then answers whatever this call waits for next. A scope it
    /// recovers first refuses every call while the store is read, so a read
    /// of the session answers that refusal meanwhile, and its view is
    /// published as soon as the scope is served. A row of the adapter's
    /// tests names every function of this file that takes a scope; one that
    /// is added to it publishes the same way before it waits, or holds the
    /// scope for no wait, or holds it only while the scope refuses its
    /// calls.
    async fn locked(
        &self,
        holder: &'static str,
        ids: &[ScopeId],
        mutate: bool,
        bodies: bool,
    ) -> Result<ArmedScopes, RuntimeStoreError> {
        let refuse = |error: SpiError| {
            if mutate {
                error.into_write()
            } else {
                error.into_read()
            }
        };
        #[cfg(any(test, feature = "test-support"))]
        self.record_call_for_test(holder, false);
        let gate = self.shared_gate(holder).await;
        // The share is with the scopes from here on: a call dropped while it
        // waits below lets it go as a call that ends does.
        let mut scopes = ArmedScopes::new(Arc::clone(&self.realm), Vec::new()).hold(gate);
        if mutate {
            self.realm.ensure_lease().await.map_err(refuse)?;
        } else {
            self.realm.check_realm().map_err(refuse)?;
        }
        // The scopes are taken one at a time, in their order, each once, and
        // each is dealt with as soon as this call has it. A poisoned scope
        // of a runtime that the writer fence recovers now is recovered
        // first, by this call. A scope that refuses its calls ends the call
        // there. A session that has no committed view gets one, of its
        // status alone while its body is not in memory: nothing has changed
        // memory under this lock. So a read of a session's status waits for
        // nothing this call waits for once it has the session: not the next
        // scope, not a load of a body (the session's or another scope's),
        // not a batch. Between the take and the publish of a usable scope
        // there is the check below, which waits for nothing, and memory's
        // own reads of the status, which wait for the in-memory image's
        // lock alone. A recovery waits for the store with the scope still
        // refusing every call, so a read of the session answers that
        // refusal meanwhile, and publishes the session's view as soon as
        // the scope is served.
        let in_order: std::collections::BTreeSet<&ScopeId> = ids.iter().collect();
        for id in in_order {
            scopes.lock_next_for(holder, id).await;
            if let Some(guard) = scopes.guards_mut().last_mut() {
                self.recover_at_the_take(guard).await;
            }
            if let Some(guard) = scopes.guards().last() {
                self.realm.check_scope(guard).map_err(refuse)?;
                // A handle of an earlier writer generation ends the call
                // here as a refused scope does, before the publish: its
                // call publishes nothing. The check waits for nothing.
                self.check_stamp(guard).map_err(refuse)?;
                if !self.committed_view_is_current(guard) {
                    self.publish_committed_session(guard).await;
                }
            }
        }
        if bodies {
            for guard in scopes.guards_mut() {
                self.ensure_loaded(guard).await.map_err(refuse)?;
                // The body is in memory now and memory is still the
                // session's committed state: the view of its status alone
                // gives way to the full one before this call changes
                // anything, so that a read of the document waits for the
                // load and not for what this call does next.
                if !self.committed_view_is_current(guard) {
                    self.publish_committed_session(guard).await;
                }
            }
        }
        if mutate {
            // The lock waits may have outlasted the window: check it again
            // before memory changes, so a lapse refuses cleanly.
            self.realm.ensure_lease().await.map_err(refuse)?;
        }
        Ok(scopes)
    }

    /// Take the store's gate shared, as every call does: at once when no
    /// cross-scope read holds it or waits for it, and otherwise counted in
    /// the realm's hand-over record while this call is in the gate's queue
    /// ([`super::handoff`]). A wait that lasts is reported, with the call
    /// that has the gate whole or waits to have it, and with `name`, the
    /// calling method's, as the call that waits.
    async fn shared_gate(&self, name: &'static str) -> tokio::sync::OwnedRwLockReadGuard<()> {
        let taken = self.realm.handoff().try_or_queue(
            || Arc::clone(&self.gate).try_read_owned().ok(),
            || LockKey::gate(&self.gate),
        );
        match taken {
            Ok(share) => share,
            Err(queued) => {
                let wait = GateShareWait::new(self.realm.handoff(), &self.gate, name);
                meerkat_core::slow_await::warn_if_slow(
                    &wait,
                    GATE_SHARE_WAIT_STEP,
                    Box::pin(async {
                        let share = queued
                            .wait(Box::pin(Arc::clone(&self.gate).read_owned()))
                            .await;
                        wait.finish();
                        share
                    }),
                )
                .await
            }
        }
    }

    /// Run one reading in-memory method under its scopes. See the module
    /// documentation. `name` is the calling method's: a call that waits for
    /// one of these scopes is told it.
    ///
    /// Cancel safety: a read is not expected to change memory, and
    /// dropping this future then changes nothing. One that did change
    /// memory is committed like a mutation: from that change until its
    /// commit is handed to a task that owns the scopes, dropping this future
    /// poisons them ([`ArmedScopes`]).
    async fn call<T, F>(
        &self,
        name: &'static str,
        mode: Mode,
        ids: Vec<ScopeId>,
        op: F,
    ) -> Result<T, RuntimeStoreError>
    where
        F: std::future::Future<Output = Result<T, RuntimeStoreError>> + Send,
        T: Send,
    {
        let scopes = self.locked(name, &ids, false, mode == Mode::Read).await?;
        self.settle(scopes, op).await
    }

    /// Run one in-memory method that changes memory under its scopes and
    /// commit what it changed before answering. See the module
    /// documentation. `name` is the calling method's, as for [`Self::call`].
    ///
    /// Cancel safety: the method and its commit run on a task that owns the
    /// scopes from the arm on. Dropping this future before the hand-off
    /// changes nothing; after it the task runs the method, lands the batch
    /// and adopts it (or poisons) whether or not anyone still waits. The
    /// method therefore owns what it works on.
    async fn mutate<T, F>(
        &self,
        name: &'static str,
        ids: Vec<ScopeId>,
        op: F,
    ) -> Result<T, RuntimeStoreError>
    where
        F: std::future::Future<Output = Result<T, RuntimeStoreError>> + Send + 'static,
        T: Send + 'static,
    {
        let scopes = self.locked(name, &ids, true, true).await?;
        #[cfg(any(test, feature = "test-support"))]
        let _armed_caller = ListedScopesForTest::enter(
            &self.armed_callers,
            ids.iter().map(ToString::to_string).collect(),
        );
        let store = self.handles();
        let task = tokio::spawn(async move {
            let mut scopes = scopes;
            // A task dropped from here on (a runtime shutdown) poisons:
            // memory may hold a change the host never got.
            scopes.arm();
            #[cfg(any(test, feature = "test-support"))]
            {
                let _parked = ListedScopesForTest::enter(
                    &store.armed_parked,
                    ids.iter().map(ToString::to_string).collect(),
                );
                drop(store.armed_park.read().await);
            }
            store.settle(scopes, op).await
        });
        match task.await {
            Ok(outcome) => outcome,
            // The task dropped its armed scopes, which poisoned them. A
            // panic of the method goes on through its caller, as it did
            // when the method ran on the caller's own future.
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            // The task's runtime shut down.
            Err(error) => {
                Err(SpiError::Misuse(format!("the store call's task failed: {error}")).into_write())
            }
        }
    }

    /// The second half of a call: run `op` over its locked `scopes` and
    /// commit what it changed before answering.
    async fn settle<T, F>(&self, mut scopes: ArmedScopes, op: F) -> Result<T, RuntimeStoreError>
    where
        F: std::future::Future<Output = Result<T, RuntimeStoreError>> + Send,
        T: Send,
    {
        let (result, touches) = journal::capture(op).await;
        if touches.whole.is_empty() && touches.entries.is_empty() {
            scopes.disarm();
            return result;
        }
        // A read is not expected to change memory; one that did is
        // committed like a mutation, and a drop from here on poisons.
        scopes.arm();
        let (deltas, runtimes) = match self.prepare_commit(scopes.guards(), &touches).await {
            Ok(prepared) => prepared,
            Err(error) => {
                // Memory changed and cannot be exported: poison what it touched.
                let cause = error.to_string();
                let touched: HashSet<ScopeId> = touches.scopes().iter().map(scope_id_of).collect();
                for guard in scopes.guards_mut() {
                    if touched.contains(guard.id()) {
                        self.realm
                            .poison_scope(guard, ScopePoisonCause::PrepareFailed, &cause);
                    }
                }
                scopes.disarm();
                return Err(error.into_write());
            }
        };
        let mut scopes = scopes
            .commit_detached(deltas)
            .await
            .map_err(SpiError::into_write)?;
        // Each committed runtime's head now pins its boot facts in the
        // folded form: the scan reads them from memory again.
        {
            let mut unfolded = self
                .unfolded_heads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for runtime_id in &runtimes {
                unfolded.remove(runtime_id);
            }
        }
        // An archived runtime with nothing left for recovery leaves
        // memory once its archive is durable.
        for runtime_id in runtimes {
            let id = ScopeId::new(RUNTIME_FAMILY, runtime_id.clone());
            if let Ok(state) = find(scopes.guards_mut(), &id) {
                self.evict_if_archived_idle(state, &runtime_id).await;
                // The batch was adopted, which took the session's committed
                // view out: memory is the committed state again, and it is
                // published before the scope is let go.
                self.publish_committed_session(state).await;
            }
        }
        result
    }

    /// Whether the session `state` is the scope of has the committed view
    /// its memory allows: one with the body's answers once the body is in
    /// memory, one of its status alone while the body is on the host. A view
    /// that holds a failure of one of memory's reads is never that: the next
    /// call that has the scope asks memory again.
    fn committed_view_is_current(&self, state: &ScopeState) -> bool {
        self.realm
            .committed_view(state.id())
            .and_then(|view| view.downcast::<CommittedSession>().ok())
            .is_some_and(|view| {
                (view.body.is_some() || !state.is_loaded()) && !view.holds_a_failed_read()
            })
    }

    /// Publish what the reads of the session `state` is the scope of are
    /// told without taking that scope ([`CommittedSession`]). The caller
    /// holds the scope at a moment when memory is its committed state.
    ///
    /// With the body in memory the view holds every answer. With the body
    /// on the host it holds the session's status alone, which memory holds
    /// of every session: the reads of the status then answer while a call
    /// loads the body, and that call publishes the full view once the body
    /// is in ([`Self::locked`], [`Self::save_whole`]).
    ///
    /// Every runtime scope gets a view, whatever its reads answer: a status
    /// read that failed in memory is told as that failure, and an id that
    /// names no session gets the view of that, what its status reads answer
    /// while there is none, once a read or a call names it. The body's
    /// answers are left out when one of their reads fails, and when the
    /// session's stored authority has no document beside it: memory's read
    /// of the decoded document answers a conflict there and its read of the
    /// bytes answers that there are none, and a view could give only one of
    /// the two. The reads of such a session's body go on under the scope's
    /// lock and answer as before. A scope that is no runtime gets no view.
    async fn publish_committed_session(&self, state: &ScopeState) {
        if state.id().family.tag != RUNTIME_FAMILY.tag {
            return;
        }
        let runtime_id = LogicalRuntimeId::new(state.id().key.clone());
        let mut committed = self.read_committed_status(&runtime_id).await;
        if state.is_loaded() {
            committed.body = match self.read_committed_body(&runtime_id).await {
                Ok(body)
                    if body.committed_bytes.is_none()
                        && body.whole_blob_store_authority.is_some() =>
                {
                    None
                }
                Ok(body) => Some(Arc::new(body)),
                Err(_) => None,
            };
        }
        self.realm
            .publish_committed_view(state, Arc::new(committed));
    }

    /// The in-memory store's answers for the status reads a
    /// [`CommittedSession`] holds: what memory holds of a session whether
    /// or not its body is loaded.
    async fn read_committed_status(&self, runtime_id: &LogicalRuntimeId) -> CommittedSession {
        let memory = &self.memory;
        CommittedSession {
            catalog_entry:
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_runtime_session_catalog_entry(
                    memory, runtime_id,
                )
                .await,
            machine_lifecycle_record:
                <InMemoryRuntimeStore as RuntimeStore>::load_machine_lifecycle_record(
                    memory, runtime_id,
                )
                .await,
            machine_lifecycle: <InMemoryRuntimeStore as RuntimeStore>::observe_machine_lifecycle(
                memory, runtime_id,
            )
            .await,
            body: None,
        }
    }

    /// The in-memory store's answers for the reads of a session's body a
    /// [`CommittedBody`] holds. The session's body is in memory.
    async fn read_committed_body(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<CommittedBody, RuntimeStoreError> {
        let memory = &self.memory;
        Ok(CommittedBody {
            whole_blob_store_authority:
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_whole_blob_store_authority(
                    memory, runtime_id,
                )
                .await?,
            session_boundary_authority:
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_session_boundary_authority(
                    memory, runtime_id,
                )
                .await?,
            session_resume_observation:
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_session_resume_observation(
                    memory, runtime_id,
                )
                .await?,
            committed_bytes:
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_committed_whole_blob_bytes(
                    memory, runtime_id,
                )
                .await?,
        })
    }

    /// What the committed view of `runtime_id`'s session tells one read,
    /// when the session has a view that holds what the read needs: `told`
    /// answers `None` for a view that does not (a read of the body, of a
    /// view published while the body was on the host). The read then
    /// answers at once, without the store's gate and without the session's
    /// scope. A realm that lost its fence refuses first, as it refuses every
    /// call. `name` is the calling method's, as for [`Self::call`].
    ///
    /// Take the view before checking the stamp. Recovery advances the
    /// generation before publishing the replacement view. An earlier
    /// handle that races with publication can therefore see its own
    /// immutable view or a refusal, never the replacement's answer.
    fn told_by_the_view<T>(
        &self,
        name: &'static str,
        runtime_id: &LogicalRuntimeId,
        told: &impl Fn(&CommittedSession) -> Option<Result<T, RuntimeStoreError>>,
    ) -> Result<Option<Result<T, RuntimeStoreError>>, RuntimeStoreError> {
        self.realm.check_realm().map_err(SpiError::into_read)?;
        let id = runtime_id_scope(runtime_id);
        let view = self.realm.committed_view(&id);
        self.check_stamp_of(&id).map_err(SpiError::into_read)?;
        let answer = view
            .and_then(|view| view.downcast::<CommittedSession>().ok())
            .and_then(|committed| told(&committed));
        // The name serves only the record a row keeps of the store's calls.
        #[cfg(any(test, feature = "test-support"))]
        if answer.is_some() {
            self.record_call_for_test(name, true);
        }
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = name;
        Ok(answer)
    }

    /// [`Self::told_by_the_view`] for a session whose view does not answer
    /// yet: take the session's scope when it is free, publish what memory
    /// holds of the session now ([`Self::publish_committed_session`]), and
    /// answer from that view, under the same hold. `None` when another call
    /// holds the scope, and when the view just published does not hold what
    /// the read needs (a read of the body, of a session whose body is on the
    /// host): the caller goes on as [`Self::committed_read`] describes. A
    /// scope that refuses its calls answers its refusal, as it does under
    /// [`Self::call`]. `name` is the calling method's, as for
    /// [`Self::call`].
    ///
    /// This is how a session gets its first view when a read names it
    /// before any call has: nothing is built for a session that nothing
    /// asks about. The take is a try through the realm's hand-over record,
    /// as [`Self::prepare_commit`]'s take of a stray scope is: the read
    /// joins no queue, neither the gate's nor the scope's, and holds the
    /// scope for memory's own reads alone, which ask the host nothing. It
    /// takes no share of the gate: it changes nothing in memory, and a read
    /// across the scopes, which has the gate whole, reads memory and no
    /// view.
    async fn told_by_a_view_taken_now<T>(
        &self,
        name: &'static str,
        runtime_id: &LogicalRuntimeId,
        told: &impl Fn(&CommittedSession) -> Option<Result<T, RuntimeStoreError>>,
    ) -> Result<Option<Result<T, RuntimeStoreError>>, RuntimeStoreError> {
        let id = runtime_id_scope(runtime_id);
        let cell = self.realm.cell(&id);
        let guard = match self
            .realm
            .handoff()
            .try_or_queue_scope(&id, &cell, Some(name))
        {
            Ok(guard) => guard,
            Err(refused) => {
                // The refused take is dropped at once, which takes it out of
                // the record's count: this read waits in no queue here.
                drop(refused);
                return Ok(None);
            }
        };
        // Let go through the record when this function ends, as every scope
        // a call holds. Nothing is armed: the read changes nothing.
        let scopes = ArmedScopes::new(Arc::clone(&self.realm), vec![guard]);
        for state in scopes.guards() {
            self.realm.check_scope(state).map_err(SpiError::into_read)?;
            // As in [`Self::locked`]: a read that is refused for its stamp
            // publishes nothing.
            self.check_stamp(state).map_err(SpiError::into_read)?;
            self.publish_committed_session(state).await;
        }
        // Asked under the hold: no adopted batch, poison or eviction takes
        // the view out between its publish and this look.
        self.told_by_the_view(name, runtime_id, told)
    }

    /// Run one read of a session's committed state: `told` over the
    /// session's committed view when the view holds what the read needs
    /// ([`Self::told_by_the_view`]), and otherwise `op`, the in-memory read,
    /// under the session's scope ([`Self::call`] with `mode`). `name` is the
    /// calling method's, as for [`Self::call`].
    ///
    /// A session that has no view yet is asked of memory at once when its
    /// scope is free ([`Self::told_by_a_view_taken_now`]), which publishes
    /// its view: every later read answers from that. So is a session whose
    /// view holds a failure of one of memory's reads, which is not kept
    /// past the hold it was read under; while a call holds the scope, that
    /// failure is the read's answer, at once.
    ///
    /// A read that has to wait, for the store's gate or for the scope, keeps
    /// its place in the queue and listens for a published view meanwhile;
    /// when the session's view holds what the read needs it answers from it
    /// and leaves the queue. Three waits end that way. A read that found the
    /// scope taken by a call that has not published yet: every call
    /// publishes the status of a session as soon as it has the session's
    /// scope, before it waits for anything else ([`Self::locked`]). A read
    /// of the session's body while a call loads that body from the host:
    /// the call publishes the full view once the body is in memory and
    /// before it changes anything ([`Self::locked`], [`Self::save_whole`]),
    /// so the read waits for the load and not for the batch of the save
    /// that loaded it. And a read that fell between an adopted batch, which
    /// takes the view out, and the publish that follows it under the same
    /// hold of the scope: it answers at that publish, whatever else is
    /// queued for the gate.
    ///
    /// A scope that refuses its calls has no view and gets none. A read
    /// that finds such a scope recovers it first when the writer fence
    /// recovers it now and the store's gate and the scope are free at once
    /// ([`Self::recover_for_a_read`]): the read then answers from the view
    /// the recovery published, or under the scope. Otherwise the read
    /// answers the scope's refusal from the realm's record of the scope
    /// ([`SpiRealm::scope_refusal`]): it does not wait for the call that
    /// has the scope, a recovery included, whatever that call waits for. A
    /// read that is waiting when the scope starts to refuse, or when the
    /// realm loses its fence, is woken by the realm and answers that
    /// refusal then.
    ///
    /// Cancel safety: as [`Self::call`]. Leaving the queue drops a read that
    /// has armed nothing, which changes nothing. A read dropped while it
    /// recovers a scope leaves the scope refused.
    async fn committed_read<T, F>(
        &self,
        name: &'static str,
        mode: Mode,
        runtime_id: &LogicalRuntimeId,
        told: impl Fn(&CommittedSession) -> Option<Result<T, RuntimeStoreError>>,
        op: F,
    ) -> Result<T, RuntimeStoreError>
    where
        F: std::future::Future<Output = Result<T, RuntimeStoreError>> + Send,
        T: Send,
    {
        let failed = match self.told_by_the_view(name, runtime_id, &told)? {
            Some(Ok(answer)) => return Ok(answer),
            Some(Err(failed)) => Some(failed),
            None => None,
        };
        let id = runtime_id_scope(runtime_id);
        // A session whose scope refuses its calls has no view. A read of it
        // is a call that needs the scope: when the writer fence recovers
        // the scope now, this read recovers it, and then answers below from
        // the view the recovery published or under the scope.
        if failed.is_none() && self.realm.scope_refused(&id) {
            self.recover_for_a_read(name, &id).await;
        }
        let no_view = self.realm.committed_view(&id).is_none();
        if (no_view || failed.is_some())
            && let Some(answer) = self
                .told_by_a_view_taken_now(name, runtime_id, &told)
                .await?
        {
            return answer;
        }
        // A call holds the scope. A failure the session's view holds is what
        // memory answered under that call's hold, before the call changed
        // anything: it is this read's answer, and the read does not wait
        // for the call.
        if let Some(failed) = failed {
            return Err(failed);
        }
        let mut under_the_scope = std::pin::pin!(self.call(name, mode, vec![id.clone()], op));
        loop {
            // Listening before the view is looked at: a view published from
            // here on wakes this read, and so does a refusal the scope, or
            // the realm, starts from here on.
            let mut published = std::pin::pin!(self.realm.committed_view_published());
            published.as_mut().enable();
            if let Some(answer) = self.told_by_the_view(name, runtime_id, &told)? {
                return answer;
            }
            // No view answers, and a call has the scope or the gate. A scope
            // that refuses its calls answers its refusal here, as it would
            // under the lock.
            if let Some(refusal) = self.realm.scope_refusal(&id) {
                return Err(refusal.into_read());
            }
            tokio::select! {
                answer = &mut under_the_scope => return answer,
                () = &mut published => {}
            }
        }
    }

    /// Take the gate exclusive for a cross-scope read without holding back
    /// every other call behind a slow settle.
    ///
    /// The gate is a first-in-first-out lock: an exclusive waiter in its
    /// queue lets no new shared holder in, and a call holds the gate shared
    /// until its batch settles, for as long as the commit retry budget, and
    /// for as long again before that while its commit waits for a stopped
    /// writer. So
    /// the read takes the gate at once when it is free. While no commit
    /// settles slowly ([`SpiRealm::slow_settles`]) it queues as before, and
    /// leaves the queue if one turns slow meanwhile. While one does, it waits
    /// outside the queue and tries again whenever the count changes, and
    /// every [`SLOW_SETTLE_RETRY`], since a slow settle of another adapter
    /// on the realm does not hold this gate. The read still runs only with
    /// the gate exclusive: no call is between its change of memory and its
    /// settle, so it never reads a batch whose outcome is unknown.
    ///
    /// While it is in the gate's queue the read is counted in the realm's
    /// hand-over record ([`super::handoff`]); leaving the queue drops that
    /// wait, on the release thread when calls are queued behind it.
    ///
    /// `name` is the calling method's: the record keeps it as the call that
    /// has the gate whole, or waits to have it, and a call that waits for a
    /// share is told it. The read's own wait, in the queue and outside it,
    /// is reported when it lasts, with the call inside the gate that has
    /// held a scope longest.
    async fn exclusive_gate(&self, name: &'static str) -> WholeGate {
        #[cfg(any(test, feature = "test-support"))]
        self.record_call_for_test(name, false);
        let taken = self.realm.handoff().try_whole(&self.gate, name, || {
            Arc::clone(&self.gate).try_write_owned().ok()
        });
        if let Some(gate) = taken {
            return self.whole(gate);
        }
        let waited = async {
            let mut slow = self.realm.slow_settles();
            // Once the settle count can change no more, the gate is waited
            // for in its queue.
            let mut settles_gone = false;
            loop {
                let taken = self.realm.handoff().try_whole(&self.gate, name, || {
                    Arc::clone(&self.gate).try_write_owned().ok()
                });
                if let Some(gate) = taken {
                    return self.whole(gate);
                }
                if settles_gone || *slow.borrow_and_update() == 0 {
                    let queued =
                        match self
                            .realm
                            .handoff()
                            .try_or_queue_whole(&self.gate, name, || {
                                Arc::clone(&self.gate).try_write_owned().ok()
                            }) {
                            Ok(gate) => return self.whole(gate),
                            Err(queued) => queued,
                        };
                    let mut wait = queued.wait(Box::pin(Arc::clone(&self.gate).write_owned()));
                    if settles_gone {
                        return self.whole(wait.await);
                    }
                    tokio::select! {
                        biased;
                        gate = &mut wait => return self.whole(gate),
                        // A settle turned slow: leave the queue. The watch's
                        // guard stays inside this future (it is not `Send`).
                        gone = async { slow.wait_for(|count| *count > 0).await.is_err() } => {
                            if gone {
                                return self.whole(wait.await);
                            }
                        }
                    }
                } else {
                    tokio::select! {
                        changed = slow.changed() => settles_gone = changed.is_err(),
                        () = tokio::time::sleep(SLOW_SETTLE_RETRY) => {}
                    }
                }
            }
        };
        let wait = GateWholeWait::new(self.realm.handoff(), &self.gate, name);
        meerkat_core::slow_await::warn_if_slow(
            &wait,
            GATE_WHOLE_WAIT_STEP,
            Box::pin(async {
                let whole = waited.await;
                wait.finish();
                whole
            }),
        )
        .await
    }

    fn whole(&self, gate: tokio::sync::OwnedRwLockWriteGuard<()>) -> WholeGate {
        WholeGate {
            realm: Arc::clone(&self.realm),
            gate: Some(gate),
        }
    }

    /// A cross-scope read of the memory of `families`: exclusive gate (no
    /// commit in flight), and refused typed while the realm, or a scope of
    /// one of those families, is poisoned or quarantined
    /// ([`SpiRealm::check_cross_scope_read_of`]). Before it takes the gate,
    /// the read recovers the poisoned runtime scopes the writer fence
    /// recovers now ([`Self::recover_refused_runtimes`]), so that one
    /// interrupted runtime does not refuse the read for every runtime once
    /// its writer is back. `name` is the calling method's, as for
    /// [`Self::exclusive_gate`].
    async fn cross_scope_read<T, F>(
        &self,
        name: &'static str,
        families: &[ScopeFamily],
        op: F,
    ) -> Result<T, RuntimeStoreError>
    where
        F: std::future::Future<Output = Result<T, RuntimeStoreError>> + Send,
        T: Send,
    {
        self.recover_refused_runtimes(name, families).await;
        let _gate = self.exclusive_gate(name).await;
        self.realm
            .check_cross_scope_read_of(families)
            .map_err(SpiError::into_read)?;
        Self::read_memory(op).await
    }

    /// A cross-scope read of the runtimes that answers per runtime:
    /// exclusive gate (no commit in flight), refused while the realm is
    /// poisoned, and answered with the runtime scopes that refuse every
    /// call, poisoned or quarantined, each with its refusal, read under the
    /// same gate. The caller answers each of them fail closed: a poisoned
    /// runtime's memory may differ from the host and a quarantined one is not
    /// in memory, so what memory says of it is never the answer, and it is
    /// never left out. A quarantined runtime the realm cannot name by its id
    /// (its store name hashes the id, and no call named it yet) comes in the
    /// third part, by its scope's name: the read answers every other runtime.
    /// `name` is the calling method's, as for [`Self::exclusive_gate`].
    async fn cross_scope_read_per_runtime<T, F>(
        &self,
        name: &'static str,
        op: F,
    ) -> Result<(T, Vec<(ScopeId, RefusedScope)>, Vec<RefusedScope>), RuntimeStoreError>
    where
        F: std::future::Future<Output = Result<T, RuntimeStoreError>> + Send,
        T: Send,
    {
        let _gate = self.exclusive_gate(name).await;
        self.realm.check_realm().map_err(SpiError::into_read)?;
        let (refused, unnamed) = self.realm.refused_scopes_of(RUNTIME_FAMILY);
        let answer = Self::read_memory(op).await?;
        Ok((answer, refused, unnamed))
    }

    /// Run a read of memory, refused when it changed the store.
    async fn read_memory<T, F>(op: F) -> Result<T, RuntimeStoreError>
    where
        F: std::future::Future<Output = Result<T, RuntimeStoreError>> + Send,
        T: Send,
    {
        let (result, touches) = journal::capture(op).await;
        if !(touches.whole.is_empty() && touches.entries.is_empty()) {
            return Err(
                SpiError::Misuse("a cross-scope read changed the store".into()).into_read(),
            );
        }
        result
    }

    /// Load a scope's body into memory when it is not resident yet. A body
    /// that does not import poisons the scope: memory may hold part of it.
    /// A load that meets a typed conflict quarantines the scope instead
    /// ([`SpiRealm::load_body`]): nothing of it reached memory.
    async fn ensure_loaded(&self, state: &mut ScopeState) -> Result<(), SpiError> {
        if state.is_loaded() {
            return Ok(());
        }
        let Some(scope) = touch_scope_of(state.id())? else {
            return Ok(());
        };
        let body = self.realm.load_body(state).await?;
        self.install_body(state, &scope, body).await
    }

    /// Install in memory the `body` the realm loaded for `state`'s scope,
    /// and mark the scope loaded. A body that does not import poisons the
    /// scope: memory may hold part of it. A segmented session document that
    /// does not hold together answers as corrupt before the importer sees
    /// anything, and does not poison: nothing of it reached memory.
    async fn install_body(
        &self,
        state: &mut ScopeState,
        scope: &TouchScope,
        body: BTreeMap<String, Arc<Vec<u8>>>,
    ) -> Result<(), SpiError> {
        // A document the host holds as segments is whole again before the
        // importer sees it. One that does not hold together (a segment
        // missing or altered, a manifest this build does not read) answers
        // as corrupt, as an entry's damaged chunk does. Nothing has reached
        // memory by then, and this adapter's record of the scope's manifests
        // is written only by a load that held together: the scope stays
        // unloaded, and the next call reads it again.
        let body = match scope {
            TouchScope::Runtime(runtime_id) => self.documents.import_body(runtime_id, body)?,
            TouchScope::KeyBinding { .. } | TouchScope::MemberHighWater(_) => body,
        };
        // The import holds the in-memory lock without awaiting: it lands
        // whole or not at all, so a dropped call leaves the scope unloaded.
        if let Err(error) = self.memory.journal_import(scope, &body).await {
            let cause = format!("its body did not import: {error}");
            self.realm
                .poison_scope(state, ScopePoisonCause::ImportFailed, &cause);
            return Err(memory_error(error));
        }
        state.mark_loaded();
        // Memory now holds the runtime's full facts, its ops lifecycle
        // snapshot among them: the scan reads them there instead of failing
        // closed on its head.
        if let TouchScope::Runtime(runtime_id) = scope {
            self.unfolded_heads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(runtime_id);
        }
        Ok(())
    }

    /// Turn what a call touched into one delta per changed locked scope
    /// (paired with its index among `guards`), and name the runtimes whose
    /// archive may let their body leave memory. A touch outside the locked
    /// scopes is refused and poisons that scope, or the realm when the
    /// scope is busy.
    async fn prepare_commit(
        &self,
        guards: &[ScopeGuard],
        touches: &Touches,
    ) -> Result<(Vec<(usize, ScopeDelta)>, Vec<String>), SpiError> {
        let locked: HashSet<ScopeId> = guards.iter().map(|guard| guard.id().clone()).collect();
        let stray: Vec<ScopeId> = touches
            .scopes()
            .iter()
            .map(scope_id_of)
            .filter(|id| !locked.contains(id))
            .collect();
        if !stray.is_empty() {
            let cause = format!(
                "a call changed {} outside the scopes it locked",
                stray
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            for id in &stray {
                let cell = self.realm.cell(id);
                // Taken and let go through the realm's record, as every
                // scope a call holds. The take is a try: this call does not
                // wait for the scope, and a scope that is taken poisons the
                // realm (the refused take is dropped at once, which takes it
                // out of the record's count). The release hands the scope to
                // a call that queued for it meanwhile where that call can
                // run.
                match self.realm.handoff().try_or_queue_scope(id, &cell, None) {
                    Ok(mut state) => {
                        self.realm
                            .poison_scope(&mut state, ScopePoisonCause::StrayTouch, &cause);
                        self.realm.handoff().release(vec![state], None);
                    }
                    Err(refused) => {
                        drop(refused);
                        return Err(self.realm.poison_all(cause));
                    }
                }
            }
            return Err(SpiError::Misuse(cause));
        }
        let exports = self
            .memory
            .journal_export(touches)
            .await
            .map_err(memory_error)?;
        let mut deltas = Vec::new();
        let mut runtimes = Vec::new();
        for (index, guard) in guards.iter().enumerate() {
            let Some(scope) = touch_scope_of(guard.id())? else {
                continue;
            };
            let Some(export) = exports.get(&scope) else {
                continue;
            };
            // A runtime's session documents go to the host in the form the
            // host declared ([`SegmentedDocuments`]); every other entry, and
            // every other scope, as the call exported it.
            let delta = if guard.wants_full_image() {
                let image = self
                    .memory
                    .journal_export_full(&scope)
                    .await
                    .map_err(memory_error)?;
                ScopeDelta::Full(match &scope {
                    TouchScope::Runtime(runtime_id) => {
                        self.documents.export_image(runtime_id, image)?
                    }
                    TouchScope::KeyBinding { .. } | TouchScope::MemberHighWater(_) => image,
                })
            } else {
                let changes = changes_of(guard, export);
                ScopeDelta::Changes(match &scope {
                    TouchScope::Runtime(runtime_id) => self
                        .documents
                        .export_changes(runtime_id, guard, export, changes)?,
                    TouchScope::KeyBinding { .. } | TouchScope::MemberHighWater(_) => changes,
                })
            };
            if let TouchScope::Runtime(runtime_id) = &scope {
                runtimes.push(runtime_id.clone());
            }
            deltas.push((index, delta));
        }
        Ok((deltas, runtimes))
    }

    /// Lock one mob's host record scopes: gate shared, self-fence (again
    /// after the locks for a change), locks, poison checks. The gate
    /// travels with the scopes. `name` is the calling method's, as for
    /// [`Self::call`]. The scopes are the adapter's own record scopes,
    /// never a session's: a session's scope is taken through
    /// [`Self::locked`], which publishes its status.
    async fn mob_host_scopes(
        &self,
        name: &'static str,
        ids: &[ScopeId],
        mutate: bool,
    ) -> Result<ArmedScopes, RuntimeStoreError> {
        debug_assert!(
            ids.iter().all(|id| id.family.tag != RUNTIME_FAMILY.tag),
            "a session's scope is taken through `locked`"
        );
        let refuse = |error: SpiError| {
            if mutate {
                error.into_write()
            } else {
                error.into_read()
            }
        };
        let gate = self.shared_gate(name).await;
        let mut scopes = ArmedScopes::new(Arc::clone(&self.realm), Vec::new()).hold(gate);
        if mutate {
            self.realm.ensure_lease().await.map_err(refuse)?;
        } else {
            self.realm.check_realm().map_err(refuse)?;
        }
        scopes.lock_for(name, ids).await;
        for guard in scopes.guards() {
            self.realm.check_scope(guard).map_err(refuse)?;
        }
        if mutate {
            self.realm.ensure_lease().await.map_err(refuse)?;
        }
        Ok(scopes)
    }

    /// Commit record scope changes, each scope's value setting its record
    /// entry or removing it (and so the scope) when `None`, then `apply`
    /// them to the records in memory. Both run on a task that owns the
    /// scopes and the gate, so a caller dropped meanwhile still leaves
    /// memory and host agreeing.
    async fn commit_records(
        &self,
        scopes: ArmedScopes,
        changes: BTreeMap<ScopeId, Option<Vec<u8>>>,
        apply: impl FnOnce(&mut MobHostRecords) + Send + 'static,
    ) -> Result<(), RuntimeStoreError> {
        let mut deltas = Vec::with_capacity(changes.len());
        for (index, guard) in scopes.guards().iter().enumerate() {
            if let Some(value) = changes.get(guard.id()) {
                deltas.push((
                    index,
                    ScopeDelta::Changes(vec![(
                        RECORD_ENTRY.to_string(),
                        value.clone().map(Arc::new),
                    )]),
                ));
            }
        }
        if deltas.len() != changes.len() {
            return Err(SpiError::Misuse("a record scope is not locked".into()).into_write());
        }
        let records = Arc::clone(&self.mob_host);
        let task = tokio::spawn(async move {
            let mut scopes = scopes;
            // A task dropped mid-commit (a runtime shutdown) poisons: the
            // batch may land without memory following it.
            scopes.arm();
            let outcome = scopes.commit_in_place(deltas).await;
            if outcome.is_ok() {
                apply(&mut lock_records(&records));
            }
            outcome
        });
        match task.await {
            Ok(outcome) => outcome.map_err(SpiError::into_write),
            Err(error) => {
                Err(SpiError::Misuse(format!("the host commit task failed: {error}")).into_write())
            }
        }
    }

    /// Install `subject_key`'s audit log in memory when its scope's rows are
    /// not folded yet: load the body, check that its entries are the
    /// sequences 0, 1, 2, ... and mark the scope loaded. The scope must be
    /// locked in `scopes`.
    async fn ensure_tool_grant_audit_loaded(
        &self,
        scopes: &mut ArmedScopes,
        subject_key: &str,
        mutate: bool,
    ) -> Result<(), RuntimeStoreError> {
        let refuse = |error: SpiError| {
            if mutate {
                error.into_write()
            } else {
                error.into_read()
            }
        };
        let id = tool_grant_audit_scope(subject_key);
        let guard = scopes
            .guards_mut()
            .iter_mut()
            .find(|guard| guard.id() == &id)
            .ok_or_else(|| refuse(SpiError::Misuse(format!("{id} is not locked"))))?;
        if guard.is_loaded() {
            return Ok(());
        }
        let body = self.realm.load_body(guard).await.map_err(refuse)?;
        let mut rows = Vec::with_capacity(body.len());
        for ((key, value), sequence) in body.into_iter().zip(0_u64..) {
            if key != tool_grant_audit_entry_key(sequence) {
                return Err(refuse(SpiError::Corrupt(format!(
                    "{id} holds the audit entry {key:?} where sequence {sequence} belongs"
                ))));
            }
            rows.push(Vec::clone(&value));
        }
        lock_tool_grants(&self.tool_grants)
            .audit
            .insert(subject_key.to_string(), rows);
        guard.mark_loaded();
        Ok(())
    }

    /// The entries that append `audit_rows` to `subject_key`'s loaded log.
    fn tool_grant_audit_entries(
        &self,
        subject_key: &str,
        audit_rows: &[Vec<u8>],
    ) -> Vec<(String, Option<Arc<Vec<u8>>>)> {
        let first = lock_tool_grants(&self.tool_grants)
            .audit
            .get(subject_key)
            .map_or(0, Vec::len);
        (first..)
            .zip(audit_rows)
            .map(|(index, row)| {
                (
                    tool_grant_audit_entry_key(index as u64),
                    Some(Arc::new(row.clone())),
                )
            })
            .collect()
    }

    /// Commit scoped tool grant changes, each locked scope's entries as
    /// given, then `apply` them to the records in memory. Both run on a task
    /// that owns the scopes and the gate, so a caller dropped meanwhile still
    /// leaves memory and host agreeing.
    async fn commit_tool_grants(
        &self,
        scopes: ArmedScopes,
        mut changes: BTreeMap<ScopeId, Vec<(String, Option<Arc<Vec<u8>>>)>>,
        apply: impl FnOnce(&mut ToolGrantRecords) + Send + 'static,
    ) -> Result<(), RuntimeStoreError> {
        let mut deltas = Vec::with_capacity(changes.len());
        for (index, guard) in scopes.guards().iter().enumerate() {
            if let Some(entries) = changes.remove(guard.id()) {
                deltas.push((index, ScopeDelta::Changes(entries)));
            }
        }
        if !changes.is_empty() {
            return Err(SpiError::Misuse("a tool grant scope is not locked".into()).into_write());
        }
        let records = Arc::clone(&self.tool_grants);
        let task = tokio::spawn(async move {
            let mut scopes = scopes;
            // A task dropped mid-commit (a runtime shutdown) poisons: the
            // batch may land without memory following it.
            scopes.arm();
            let outcome = scopes.commit_in_place(deltas).await;
            if outcome.is_ok() {
                apply(&mut lock_tool_grants(&records));
            }
            outcome
        });
        match task.await {
            Ok(outcome) => outcome.map_err(SpiError::into_write),
            Err(error) => {
                Err(SpiError::Misuse(format!("the host commit task failed: {error}")).into_write())
            }
        }
    }
}

#[cfg(test)]
impl SpiRuntimeStore {
    /// The full image memory holds for a runtime.
    pub(crate) async fn export_runtime_for_test(
        &self,
        runtime_id: &str,
    ) -> BTreeMap<String, Arc<Vec<u8>>> {
        self.memory
            .journal_export_full(&TouchScope::Runtime(runtime_id.to_string()))
            .await
            .unwrap_or_default()
    }

    /// Whether the session of `runtime_id` has a committed view now, of
    /// its status at least.
    pub(crate) fn has_committed_session_for_test(&self, runtime_id: &LogicalRuntimeId) -> bool {
        self.realm
            .committed_view(&runtime_id_scope(runtime_id))
            .is_some()
    }

    /// Whether the committed view of `runtime_id`'s session holds the
    /// answers of its body now.
    pub(crate) fn has_committed_body_for_test(&self, runtime_id: &LogicalRuntimeId) -> bool {
        self.realm
            .committed_view(&runtime_id_scope(runtime_id))
            .and_then(|view| view.downcast::<CommittedSession>().ok())
            .is_some_and(|view| view.body.is_some())
    }

    /// Take the committed view of `runtime_id`'s session out, as a call
    /// that adopted a batch without publishing leaves the session.
    pub(crate) fn drop_committed_session_for_test(&self, runtime_id: &LogicalRuntimeId) {
        self.realm
            .drop_committed_view_for_test(&runtime_id_scope(runtime_id));
    }

    /// `count` committed views of `runtime_id`'s session, each built as the
    /// one the adapter publishes: what one view holds, for a row that
    /// measures it.
    pub(crate) async fn committed_sessions_for_test(
        &self,
        runtime_id: &LogicalRuntimeId,
        count: usize,
    ) -> Vec<Arc<dyn std::any::Any + Send + Sync>> {
        let mut views: Vec<Arc<dyn std::any::Any + Send + Sync>> = Vec::with_capacity(count);
        for _ in 0..count {
            let mut view = self.read_committed_status(runtime_id).await;
            let Ok(body) = self.read_committed_body(runtime_id).await else {
                continue;
            };
            view.body = Some(Arc::new(body));
            views.push(Arc::new(view));
        }
        views
    }

    /// `count` views of the status alone of `runtime_id`'s session, each
    /// built as the one a read or a call publishes for a session whose body
    /// is on the host: what such a view holds, for a row that measures it.
    pub(crate) async fn committed_statuses_for_test(
        &self,
        runtime_id: &LogicalRuntimeId,
        count: usize,
    ) -> Vec<Arc<dyn std::any::Any + Send + Sync>> {
        let mut views: Vec<Arc<dyn std::any::Any + Send + Sync>> = Vec::with_capacity(count);
        for _ in 0..count {
            views.push(Arc::new(self.read_committed_status(runtime_id).await));
        }
        views
    }

    /// How many calls the realm's hand-over record counts as queued for
    /// this store's gate now.
    pub(crate) fn queued_for_the_gate_for_test(&self) -> usize {
        self.realm.handoff().queued_for(&LockKey::gate(&self.gate))
    }

    /// Publish the committed view of the session `state` is the scope of,
    /// as a call that holds that scope does: for a row that holds the scope
    /// itself.
    pub(crate) async fn publish_committed_session_for_test(&self, state: &ScopeState) {
        self.publish_committed_session(state).await;
    }

    /// The in-memory store this adapter keeps, for a row that arms one of
    /// its test hooks.
    pub(crate) fn memory_for_test(&self) -> &InMemoryRuntimeStore {
        &self.memory
    }

    /// Whether a runtime's body is resident.
    pub(crate) async fn runtime_loaded_for_test(&self, runtime_id: &str) -> bool {
        self.realm
            .cell(&runtime_id_scope(&LogicalRuntimeId::new(runtime_id)))
            .lock()
            .await
            .is_loaded()
    }

    /// Hold the in-memory image's lock, as any in-memory step does while it
    /// runs.
    pub(crate) async fn hold_image_lock_for_test(&self) -> impl Drop + '_ {
        self.memory.hold_state_lock_for_test().await
    }

    /// Lock `ids` as a reading call does, the gate shared and the scopes,
    /// until the answer is dropped.
    pub(crate) async fn locked_for_test(
        &self,
        ids: &[ScopeId],
    ) -> Result<ArmedScopes, RuntimeStoreError> {
        self.locked("locked_for_test", ids, false, false).await
    }

    /// Hold the gate whole, as a cross-scope read does while it runs.
    pub(crate) async fn hold_whole_gate_for_test(&self) -> impl Drop + Send + '_ {
        self.exclusive_gate("hold_whole_gate_for_test").await
    }

    /// What the commit of a call that holds `guards` answers when the call
    /// changed the runtime `stray`, whose scope it did not lock. No call of
    /// the store does that; the commit refuses it and poisons the scope.
    pub(crate) async fn prepare_commit_of_a_stray_touch_for_test(
        &self,
        guards: &[ScopeGuard],
        stray: &str,
    ) -> Result<(), SpiError> {
        let mut touches = Touches::default();
        touches.whole.insert((
            TouchScope::Runtime(stray.to_string()),
            journal::Group::InputStates,
        ));
        self.prepare_commit(guards, &touches).await.map(|_| ())
    }

    /// The method that has the gate whole, and the method that has waited
    /// longest to have it whole, as the realm's hand-over record keeps them.
    pub(crate) fn whole_gate_calls_for_test(&self) -> (Option<&'static str>, Option<&'static str>) {
        self.realm.handoff().whole_of_gate(&self.gate)
    }

    /// Whether the adapter holds a record of the manifests a runtime's
    /// scope keeps.
    pub(crate) fn manifests_recorded_for_test(&self, runtime_id: &str) -> bool {
        self.documents.recorded_for_test(runtime_id)
    }
}

/// The store's gate held whole. It is let go through the realm's hand-over
/// record: in place when no call is queued for the gate, on the release
/// thread otherwise ([`super::handoff`]).
struct WholeGate {
    realm: Arc<SpiRealm>,
    gate: Option<tokio::sync::OwnedRwLockWriteGuard<()>>,
}

impl Drop for WholeGate {
    fn drop(&mut self) {
        if let Some(gate) = self.gate.take() {
            self.realm.handoff().release_whole(gate);
        }
    }
}

/// The controller custody of an [`SpiRuntimeStore`]: the in-memory custody
/// plus the realm gate held exclusive, so no host commit is in flight while
/// a controller visits the runtimes.
struct SpiControllerCustody<'a> {
    inner: Box<dyn crate::store::RuntimeStoreControllerCustody + 'a>,
    _gate: WholeGate,
}

impl crate::store::RuntimeStoreControllerCustody for SpiControllerCustody<'_> {
    fn visit_runtimes(
        &self,
        visit: &mut dyn FnMut(&crate::store::RuntimeStoreControllerRuntime) -> bool,
    ) -> Result<bool, RuntimeStoreError> {
        self.inner.visit_runtimes(visit)
    }
}

#[async_trait::async_trait]
impl RuntimeSessionAuthorityOps for SpiRuntimeStore {
    /// The in-memory custody under the realm gate held exclusive. A
    /// controller visits every runtime, so the custody refuses typed while
    /// any runtime scope is poisoned; a poisoned scope of another family
    /// does not refuse it.
    fn try_controller_mutation_custody<'a>(
        &'a self,
        claim: &'a crate::store::RuntimeStoreExecutionClaim,
    ) -> Result<Box<dyn crate::store::RuntimeStoreControllerCustody + 'a>, RuntimeStoreError> {
        self.realm
            .check_cross_scope_read_of(&[RUNTIME_FAMILY])
            .map_err(SpiError::into_write)?;
        let gate = self
            .realm
            .handoff()
            .try_whole(&self.gate, "try_controller_mutation_custody", || {
                Arc::clone(&self.gate).try_write_owned().ok()
            })
            .ok_or_else(|| {
                RuntimeStoreError::WriteFailed(
                    "controller administration memory writer is busy".into(),
                )
            })?;
        let gate = self.whole(gate);
        let inner =
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::try_controller_mutation_custody(
                &self.memory,
                claim,
            )?;
        Ok(Box::new(SpiControllerCustody { inner, _gate: gate }))
    }

    fn commit_outcome_deadline(&self) -> Option<std::time::Duration> {
        <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::commit_outcome_deadline(&self.memory)
    }

    fn execution_custody(&self) -> Option<&crate::store::RuntimeStoreExecutionCustody> {
        <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::execution_custody(&self.memory)
    }

    fn session_persistence_profile(&self) -> crate::store::RuntimeSessionPersistenceProfile {
        <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::session_persistence_profile(
            &self.memory,
        )
    }

    fn session_boundary_authority_read_cost(&self) -> RuntimeSessionAuthorityReadCost {
        <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::session_boundary_authority_read_cost(
            &self.memory,
        )
    }

    async fn activate_head_canonical_runtime_authority(
        &self,
        authority: meerkat_core::VerifiedHeadCanonicalAuthority,
    ) -> Result<crate::store::HeadCanonicalRuntimeAuthorityActivation, RuntimeStoreError> {
        let ids = Vec::new();
        let step = {
            let memory = self.memory.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::activate_head_canonical_runtime_authority(&memory, authority).await
            }
        };
        self.mutate("activate_head_canonical_runtime_authority", ids, step)
            .await
    }

    async fn write_prepared_head_canonical_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: crate::store::PreparedHeadCanonicalProvisionalTail,
    ) -> Result<meerkat_core::HeadCanonicalProvisionalTailAuthority, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::write_prepared_head_canonical_provisional_tail(&memory, &runtime_id, prepared).await
            }
        };
        self.mutate("write_prepared_head_canonical_provisional_tail", ids, step)
            .await
    }

    async fn load_head_canonical_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<meerkat_core::HeadCanonicalProvisionalTailAuthority>, RuntimeStoreError>
    {
        self.call("load_head_canonical_provisional_tail", Mode::Read, vec![runtime_id_scope(runtime_id)], <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_head_canonical_provisional_tail(&self.memory, runtime_id)).await
    }

    async fn discard_head_canonical_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &meerkat_core::HeadCanonicalProvisionalTailAuthority,
    ) -> Result<bool, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let expected = expected.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::discard_head_canonical_provisional_tail(&memory, &runtime_id, &expected).await
            }
        };
        self.mutate("discard_head_canonical_provisional_tail", ids, step)
            .await
    }

    async fn load_durable_tail_recovery_source(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<crate::store::PreparedDurableTailRecoverySource>, RuntimeStoreError> {
        self.call(
            "load_durable_tail_recovery_source",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_durable_tail_recovery_source(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn commit_prepared_session_boundary_execution(
        &self,
        runtime_id: &LogicalRuntimeId,
        execution: crate::store::PreparedRuntimeSessionCommitExecution,
    ) -> Result<crate::store::PreparedRuntimeSessionCommitResult, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::commit_prepared_session_boundary_execution(&memory, &runtime_id, execution).await
            }
        };
        self.mutate("commit_prepared_session_boundary_execution", ids, step)
            .await
    }

    async fn load_durable_tail_recovery_receipts(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
    ) -> Result<Vec<crate::store::PreparedRecoveryReceiptSource>, RuntimeStoreError> {
        self.call("load_durable_tail_recovery_receipts", Mode::Read, vec![runtime_id_scope(runtime_id)], <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_durable_tail_recovery_receipts(&self.memory, runtime_id, run_id)).await
    }

    async fn load_committed_recovery_boundary(
        &self,
        runtime_id: &LogicalRuntimeId,
        candidate_id: &str,
    ) -> Result<Option<crate::store::CommittedRecoveryBoundary>, RuntimeStoreError> {
        self.call(
            "load_committed_recovery_boundary",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_committed_recovery_boundary(
                &self.memory,
                runtime_id,
                candidate_id,
            ),
        )
        .await
    }

    async fn load_whole_blob_store_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<WholeBlobStoreAuthority>, RuntimeStoreError> {
        self.committed_read(
            "load_whole_blob_store_authority",
            Mode::Read,
            runtime_id,
            |view| {
                view.body
                    .as_ref()
                    .map(|body| Ok(body.whole_blob_store_authority.clone()))
            },
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_whole_blob_store_authority(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn load_session_boundary_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<RuntimeSessionAuthority>, RuntimeStoreError> {
        self.committed_read(
            "load_session_boundary_authority",
            Mode::Read,
            runtime_id,
            |view| {
                view.body
                    .as_ref()
                    .map(|body| Ok(body.session_boundary_authority.clone()))
            },
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_session_boundary_authority(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn load_session_resume_observation(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RuntimeSessionResumeObservation, RuntimeStoreError> {
        self.committed_read(
            "load_session_resume_observation",
            Mode::Read,
            runtime_id,
            |view| {
                view.body
                    .as_ref()
                    .map(|body| Ok(body.session_resume_observation.clone()))
            },
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_session_resume_observation(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn delete_runtime_session_catalog_entry(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::delete_runtime_session_catalog_entry(&memory, &runtime_id).await
            }
        };
        self.mutate("delete_runtime_session_catalog_entry", ids, step)
            .await
    }

    async fn load_runtime_session_catalog_entry(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<crate::store::RuntimeSessionCatalogEntry>, RuntimeStoreError> {
        self.committed_read(
            "load_runtime_session_catalog_entry",
            Mode::ReadPinned,
            runtime_id,
            |view| Some(view.catalog_entry.clone()),
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_runtime_session_catalog_entry(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    /// Answered from memory as a cross-scope read of the runtimes. A poisoned
    /// runtime's catalog entry cannot be trusted and leaving it out would
    /// read as a deleted session, so the listing refuses typed while any
    /// runtime scope is poisoned, naming them; a poisoned scope of another
    /// family does not refuse it.
    async fn list_runtime_session_catalog_entries(
        &self,
        filter: meerkat_core::SessionFilter,
    ) -> Result<Vec<crate::store::RuntimeSessionCatalogEntry>, RuntimeStoreError> {
        self.cross_scope_read("list_runtime_session_catalog_entries", &[RUNTIME_FAMILY], <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::list_runtime_session_catalog_entries(&self.memory, filter)).await
    }

    async fn load_committed_whole_blob_bytes(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<(Arc<Vec<u8>>, WholeBlobStoreAuthority)>, RuntimeStoreError> {
        self.committed_read(
            "load_committed_whole_blob_bytes",
            Mode::Read,
            runtime_id,
            |view| {
                view.body
                    .as_ref()
                    .map(|body| Ok(body.committed_bytes.clone()))
            },
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_committed_whole_blob_bytes(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn load_committed_whole_blob_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobSnapshot>, RuntimeStoreError> {
        self.committed_read(
            "load_committed_whole_blob_snapshot",
            Mode::Read,
            runtime_id,
            // The document is decoded for this answer, as the in-memory
            // store decodes it for each of its own: the view keeps the
            // bytes, not a second transcript.
            |view| {
                view.body.as_ref().map(|body| {
                    body.committed_bytes
                        .as_ref()
                        .map(|(bytes, authority)| {
                            CommittedWholeBlobSnapshot::new(Arc::clone(bytes), authority.clone())
                        })
                        .transpose()
                })
            },
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_committed_whole_blob_snapshot(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn commit_prepared_whole_blob_snapshot_cas(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobSnapshotCas,
    ) -> Result<WholeBlobSnapshotCasOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::commit_prepared_whole_blob_snapshot_cas(&memory, &runtime_id, prepared).await
            }
        };
        self.mutate("commit_prepared_whole_blob_snapshot_cas", ids, step)
            .await
    }

    async fn write_prepared_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobProvisionalTail,
    ) -> Result<WholeBlobProvisionalTailAuthority, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::write_prepared_whole_blob_provisional_tail(&memory, &runtime_id, prepared).await
            }
        };
        self.mutate("write_prepared_whole_blob_provisional_tail", ids, step)
            .await
    }

    async fn load_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobProvisionalTail>, RuntimeStoreError> {
        self.call(
            "load_whole_blob_provisional_tail",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_whole_blob_provisional_tail(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn discard_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &WholeBlobProvisionalTailAuthority,
    ) -> Result<bool, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let expected = expected.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::discard_whole_blob_provisional_tail(&memory, &runtime_id, &expected).await
            }
        };
        self.mutate("discard_whole_blob_provisional_tail", ids, step)
            .await
    }
}

#[async_trait::async_trait]
impl RuntimeStore for SpiRuntimeStore {
    fn session_authority_ops(&self) -> &dyn RuntimeSessionAuthorityOps {
        self
    }

    /// One writer process holds the realm fence: no other process can host
    /// a session of this store while this one serves it.
    fn hosting_capability(&self) -> crate::session_hosting::HostingCapability {
        crate::session_hosting::HostingCapability::ProcessLocal
    }

    /// The realm's self-fence: its window closes when a renew fails or the
    /// last successful acquire or renew started more than the lease minus
    /// the host-declared margin ago, and a dispatch waits on a closed one
    /// for the realm's re-acquire.
    fn self_fence(&self) -> Option<Arc<dyn meerkat_core::host_store::SelfFence>> {
        Some(Arc::clone(&self.realm) as Arc<dyn meerkat_core::host_store::SelfFence>)
    }

    /// The realm refuses every call until it is reopened, or the runtime's
    /// scope does: it is poisoned, or quarantined. A poisoned scope stops
    /// refusing when it is recovered, by a call through the store itself
    /// that needs it or by an open of a generation
    /// ([`RuntimeStore::open_runtime_generation`]), and this answers `false`
    /// for it from then on. Until then it answers `true`, also while the
    /// next such call would recover the scope: nothing is recovered by
    /// asking. A handle stamped with an earlier writer generation of the
    /// runtime answers `true`: every call it makes for the runtime is
    /// refused.
    fn refuses_runtime_until_reopen(&self, runtime_id: &LogicalRuntimeId) -> bool {
        let scope = runtime_id_scope(runtime_id);
        self.realm.realm_poisoned().is_some()
            || self.realm.scope_refused(&scope)
            || self.check_stamp_of(&scope).is_err()
    }

    /// A handle stamped with the writer generation of the runtime's scope,
    /// read under the scope's lock. On a usable scope the generation does
    /// not advance: a registration built now and one built before it hold
    /// the same generation.
    ///
    /// A poisoned scope is recovered here when it can be: the runtime is
    /// served from what the store holds, its generation advances, and the
    /// handle answered is of the new generation, so every handle stamped
    /// before is refused. A scope that is not recovered (its writer is not
    /// live or still holds the token it held when the scope was poisoned,
    /// its cause is one a reload does not lift, a read of the store
    /// failed), and a quarantined one, opens no generation: the call is
    /// refused as any other call for the runtime is.
    ///
    /// This call takes the session's scope itself and not as every other
    /// call does: it answers a stamped handle, and it recovers a poisoned
    /// scope also through a handle stamped with the scope's current
    /// generation, which recovers nothing by any other call. It keeps for
    /// the reads of the session's status what every call keeps. A usable
    /// scope it holds for no wait. A poisoned scope refuses every call
    /// while the store is read, so a read answers that refusal at once, and
    /// the recovery publishes the session's view as soon as the scope is
    /// served again.
    async fn open_runtime_generation(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<Arc<dyn RuntimeStore>>, RuntimeStoreError> {
        let id = runtime_id_scope(runtime_id);
        #[cfg(any(test, feature = "test-support"))]
        self.record_call_for_test("open_runtime_generation", false);
        // As a reading call takes its scope ([`Self::locked`]), without the
        // refusal of a poisoned one.
        let gate = self.shared_gate("open_runtime_generation").await;
        let mut scopes = ArmedScopes::new(Arc::clone(&self.realm), Vec::new()).hold(gate);
        self.realm.check_realm().map_err(SpiError::into_read)?;
        scopes
            .lock_for("open_runtime_generation", std::slice::from_ref(&id))
            .await;
        let state = find(scopes.guards_mut(), &id).map_err(SpiError::into_read)?;
        if state.poison().is_some() {
            // A handle of an earlier generation recovers nothing.
            self.check_stamp(state).map_err(SpiError::into_read)?;
            self.recover_runtime(state)
                .await
                .map_err(SpiError::into_read)?;
        } else {
            self.realm.check_scope(state).map_err(SpiError::into_read)?;
            self.check_stamp(state).map_err(SpiError::into_read)?;
        }
        let generation = self.realm.generation_of(&id);
        drop(scopes);
        Ok(Some(self.stamped(id, generation)))
    }

    /// A view inherits any stamp already held for this runtime. Only
    /// opening a generation under the scope lock can recover the scope
    /// and return a successor to a handle that was current at the take.
    fn runtime_generation_view(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Option<Arc<dyn RuntimeStore>> {
        let id = runtime_id_scope(runtime_id);
        if self.is_stamped_for(&id) {
            return Some(Arc::new(self.handles()));
        }
        let generation = self.realm.generation_of(&id);
        Some(self.stamped(id, generation))
    }

    /// Every quarantined runtime scope the realm cannot name by its runtime
    /// id (its store name hashes the id, and no call named it yet), by its
    /// scope's name, from the writer fence: no store read.
    fn unnamed_refused_runtimes(&self) -> Vec<RefusedScope> {
        self.realm.refused_scopes_of(RUNTIME_FAMILY).1
    }

    /// A runtime the store refuses (its scope is poisoned or quarantined)
    /// holds work, as the scan lists it, whether or not the scan can name
    /// it; any other runtime answers by the scan.
    async fn runtime_holds_recovery_work(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<bool, RuntimeStoreError> {
        self.realm.check_realm().map_err(SpiError::into_read)?;
        let id = runtime_id_scope(runtime_id);
        self.check_stamp_of(&id).map_err(SpiError::into_read)?;
        if self.realm.scope_refused(&id) {
            return Ok(true);
        }
        let work = self.list_runtimes_with_recovery_work().await?;
        // The store-wide scan can itself recover a runtime. Do not return
        // the successor's answer through a registration it superseded.
        self.check_stamp_of(&id).map_err(SpiError::into_read)?;
        Ok(work.contains(runtime_id))
    }

    async fn commit_prepared_session_boundary_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        request: crate::store::PreparedRuntimeSessionCommit,
        write_fence: Arc<dyn crate::store::RuntimeStoreWriteFence>,
    ) -> Result<crate::store::FencedPreparedRuntimeSessionCommitOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::commit_prepared_session_boundary_with_fence(
                    &memory,
                    &runtime_id,
                    request,
                    write_fence,
                )
                .await
            }
        };
        self.mutate("commit_prepared_session_boundary_with_fence", ids, step)
            .await
    }

    fn supports_compaction_projection_outbox(&self) -> bool {
        <InMemoryRuntimeStore as RuntimeStore>::supports_compaction_projection_outbox(&self.memory)
    }

    fn input_state_batch_cas_implementation_profile(
        &self,
    ) -> InputStateBatchCasImplementationProfile {
        <InMemoryRuntimeStore as RuntimeStore>::input_state_batch_cas_implementation_profile(
            &self.memory,
        )
    }

    async fn load_runtime_delivery_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<RuntimeDeliveryAuthorityRecord>, RuntimeStoreError> {
        self.call(
            "load_runtime_delivery_authority",
            Mode::ReadPinned,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_runtime_delivery_authority(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn load_runtime_delivery_record(
        &self,
        runtime_id: &LogicalRuntimeId,
        delivery_id: &str,
    ) -> Result<Option<RuntimeDeliveryStoreRecord>, RuntimeStoreError> {
        self.call(
            "load_runtime_delivery_record",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_runtime_delivery_record(
                &self.memory,
                runtime_id,
                delivery_id,
            ),
        )
        .await
    }

    async fn compare_and_swap_runtime_delivery_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: Option<u64>,
        replacement: RuntimeDeliveryAuthorityRecord,
        inserted_delivery: Option<RuntimeDeliveryStoreRecord>,
    ) -> Result<RuntimeDeliveryAuthorityCasOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::compare_and_swap_runtime_delivery_authority(
                    &memory,
                    &runtime_id,
                    expected_revision,
                    replacement,
                    inserted_delivery,
                )
                .await
            }
        };
        self.mutate("compare_and_swap_runtime_delivery_authority", ids, step)
            .await
    }

    async fn load_continuation_key_binding(
        &self,
        owner: &str,
        key: &str,
    ) -> Result<Option<ContinuationKeyBinding>, RuntimeStoreError> {
        self.call(
            "load_continuation_key_binding",
            Mode::ReadPinned,
            vec![key_binding_scope(owner, key)],
            <InMemoryRuntimeStore as RuntimeStore>::load_continuation_key_binding(
                &self.memory,
                owner,
                key,
            ),
        )
        .await
    }

    async fn load_continuation_admission(
        &self,
        address: &LogicalRuntimeId,
        delivery_id: &str,
    ) -> Result<Option<ContinuationAdmission>, RuntimeStoreError> {
        self.call(
            "load_continuation_admission",
            Mode::Read,
            vec![runtime_id_scope(address)],
            <InMemoryRuntimeStore as RuntimeStore>::load_continuation_admission(
                &self.memory,
                address,
                delivery_id,
            ),
        )
        .await
    }

    async fn transition_continuation_admission(
        &self,
        address: &LogicalRuntimeId,
        delivery_id: &str,
        transition: ContinuationAdmissionTransition,
    ) -> Result<ContinuationAdmissionOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(address)];
        let step = {
            let memory = self.memory.clone();
            let address = address.clone();
            let delivery_id = delivery_id.to_string();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::transition_continuation_admission(
                    &memory,
                    &address,
                    &delivery_id,
                    transition,
                )
                .await
            }
        };
        self.mutate("transition_continuation_admission", ids, step)
            .await
    }

    async fn compare_and_swap_runtime_delivery_authority_with_key_binding(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: Option<u64>,
        replacement: RuntimeDeliveryAuthorityRecord,
        inserted_delivery: RuntimeDeliveryStoreRecord,
        binding: ContinuationKeyBinding,
    ) -> Result<KeyedRuntimeDeliveryCasOutcome, RuntimeStoreError> {
        let ids = vec![
            runtime_id_scope(runtime_id),
            key_binding_scope(&binding.owner, &binding.key),
        ];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::compare_and_swap_runtime_delivery_authority_with_key_binding(&memory, &runtime_id, expected_revision, replacement, inserted_delivery, binding).await
            }
        };
        self.mutate(
            "compare_and_swap_runtime_delivery_authority_with_key_binding",
            ids,
            step,
        )
        .await
    }

    /// Answered from memory as a cross-scope read of the runtimes: refused
    /// typed while any runtime scope is poisoned or quarantined, whose record
    /// cannot be trusted or is not in memory.
    /// [`Self::list_runtime_delivery_authorities_or_unavailable`] answers the
    /// others.
    async fn list_runtime_delivery_authorities(
        &self,
    ) -> Result<Vec<(LogicalRuntimeId, RuntimeDeliveryAuthorityRecord)>, RuntimeStoreError> {
        self.cross_scope_read(
            "list_runtime_delivery_authorities",
            &[RUNTIME_FAMILY],
            <InMemoryRuntimeStore as RuntimeStore>::list_runtime_delivery_authorities(&self.memory),
        )
        .await
    }

    /// Answered from memory as a cross-scope read of the runtimes, refused
    /// while the realm is poisoned: the record of every healthy runtime,
    /// every poisoned or quarantined runtime as unavailable, whether or not
    /// its memory holds a record (the batch that poisoned it may have
    /// written or removed one, and a quarantined one is not in memory), and
    /// every quarantined runtime it cannot name (its store name hashes the
    /// id, and no call named it yet) in `unnamed`, by its scope's name.
    async fn list_runtime_delivery_authorities_or_unavailable(
        &self,
    ) -> Result<RuntimeDeliveryAuthorityListing, RuntimeStoreError> {
        let (mut records, refused, unnamed) = self
            .cross_scope_read_per_runtime(
                "list_runtime_delivery_authorities_or_unavailable",
                <InMemoryRuntimeStore as RuntimeStore>::list_runtime_delivery_authorities(
                    &self.memory,
                ),
            )
            .await?;
        let unavailable: HashSet<&str> = refused.iter().map(|(id, _)| id.key.as_str()).collect();
        records.retain(|(runtime_id, _)| !unavailable.contains(runtime_id.0.as_str()));
        let unavailable = refused
            .into_iter()
            .map(|(id, refusal)| UnavailableRuntime::new(LogicalRuntimeId::new(id.key), refusal))
            .collect();
        Ok(RuntimeDeliveryAuthorityListing::new(records, unavailable).with_unnamed(unnamed))
    }

    /// Answered from memory, with no host read, as a cross-scope read (no
    /// commit in flight), refused while the realm is poisoned.
    ///
    /// The answer is complete for every runtime the realm can name. The open
    /// imported every runtime's pinned
    /// entries, its catalog entry and its lifecycle among them, and loaded
    /// the body of every runtime the same predicate named. Every later
    /// change to a runtime is a call that loads its body before memory
    /// changes. So memory holds the full facts of every runtime that had
    /// recovery work at the open or changed since. A runtime whose body is
    /// still on the host had no work at the open and has not changed since,
    /// and from its pinned entries alone the predicate again answers that
    /// it has none. The pinned facts carry the work an ops lifecycle
    /// snapshot owes from the runtime's first commit that computed it. A
    /// head committed before then may leave such work out, so its runtime
    /// is listed as holding work (fail closed) until that commit: the open
    /// recorded every such head it did not load.
    ///
    /// A poisoned runtime is listed as holding work too, whatever its memory
    /// says: the batch that poisoned it may have changed its facts in memory
    /// without the host, so they cannot be trusted either way, and leaving it
    /// out would read as a runtime with nothing to recover. So is a
    /// quarantined runtime, which is not in memory at all. Every other
    /// runtime answers from memory, so one such scope never turns the scan
    /// into a refusal. A quarantined runtime the scan cannot name (its store
    /// name hashes the id, and no call named it yet) is reported by
    /// [`RuntimeStore::unnamed_refused_runtimes`] instead, and the scan
    /// answers every other runtime.
    async fn list_runtimes_with_recovery_work(
        &self,
    ) -> Result<Vec<LogicalRuntimeId>, RuntimeStoreError> {
        let (mut listed, refused, _unnamed) = self
            .cross_scope_read_per_runtime(
                "list_runtimes_with_recovery_work",
                <InMemoryRuntimeStore as RuntimeStore>::list_runtimes_with_recovery_work(
                    &self.memory,
                ),
            )
            .await?;
        let unfolded = self
            .unfolded_heads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let present: HashSet<String> = listed.iter().map(|runtime| runtime.0.clone()).collect();
        let extra: std::collections::BTreeSet<String> = unfolded
            .into_iter()
            .chain(refused.into_iter().map(|(id, _)| id.key))
            .filter(|runtime| !present.contains(runtime))
            .collect();
        listed.extend(extra.into_iter().map(LogicalRuntimeId));
        Ok(listed)
    }

    async fn list_runtime_delivery_records(
        &self,
        runtime_id: &LogicalRuntimeId,
        after_sequence: u64,
        limit: usize,
    ) -> Result<Vec<RuntimeDeliveryStoreRecord>, RuntimeStoreError> {
        self.call(
            "list_runtime_delivery_records",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::list_runtime_delivery_records(
                &self.memory,
                runtime_id,
                after_sequence,
                limit,
            ),
        )
        .await
    }

    fn persist_auth_oauth_flow_snapshot(
        &self,
        snapshot_json: &[u8],
    ) -> Result<(), RuntimeStoreError> {
        <InMemoryRuntimeStore as RuntimeStore>::persist_auth_oauth_flow_snapshot(
            &self.memory,
            snapshot_json,
        )
    }

    fn load_auth_oauth_flow_snapshot(&self) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        <InMemoryRuntimeStore as RuntimeStore>::load_auth_oauth_flow_snapshot(&self.memory)
    }

    fn update_auth_oauth_flow_snapshot(
        &self,
        update: &mut AuthOAuthFlowSnapshotUpdate<'_>,
    ) -> Result<(), RuntimeStoreError> {
        <InMemoryRuntimeStore as RuntimeStore>::update_auth_oauth_flow_snapshot(
            &self.memory,
            update,
        )
    }

    async fn commit_session_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_delta: SerializedSessionSnapshot,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::commit_session_snapshot(
                    &memory,
                    &runtime_id,
                    session_delta,
                )
                .await
            }
        };
        self.mutate("commit_session_snapshot", ids, step).await
    }

    /// An import is one in-memory call, so it lands as one host batch
    /// (after the chunk batches of a large document): the document, its
    /// authority, its catalog entry and its pending intents' outbox rows. An
    /// import that finds the document current, or refuses, changes nothing
    /// and writes no batch.
    async fn import_whole_blob_session(
        &self,
        runtime_id: &LogicalRuntimeId,
        snapshot: SerializedSessionSnapshot,
    ) -> Result<crate::store::WholeBlobSessionImport, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::import_whole_blob_session(
                    &memory,
                    &runtime_id,
                    snapshot,
                )
                .await
            }
        };
        self.mutate("import_whole_blob_session", ids, step).await
    }

    async fn commit_prepared_whole_blob_rewrite_boundary(
        &self,
        runtime_id: &LogicalRuntimeId,
        boundary: PreparedWholeBlobRewriteStoreParts,
    ) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::commit_prepared_whole_blob_rewrite_boundary(
                    &memory,
                    &runtime_id,
                    boundary,
                )
                .await
            }
        };
        self.mutate("commit_prepared_whole_blob_rewrite_boundary", ids, step)
            .await
    }

    /// Forwarded with the re-base itself: the in-memory store implements it,
    /// so the session service re-bases this store's WholeBlob runs instead
    /// of taking the fallback.
    fn supports_whole_blob_run_rebase(&self) -> bool {
        <InMemoryRuntimeStore as RuntimeStore>::supports_whole_blob_run_rebase(&self.memory)
    }

    /// A run re-base is one in-memory call, so it lands as one host batch
    /// (plus the chunk pre-batches of its documents): the committed
    /// successor, its outbox rows, the old tail's removal and the new tail.
    async fn commit_prepared_whole_blob_run_rebase(
        &self,
        runtime_id: &LogicalRuntimeId,
        rebase: crate::store::PreparedWholeBlobRunRebaseStoreParts,
    ) -> Result<crate::store::WholeBlobRunRebaseOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::commit_prepared_whole_blob_run_rebase(
                    &memory,
                    &runtime_id,
                    rebase,
                )
                .await
            }
        };
        self.mutate("commit_prepared_whole_blob_run_rebase", ids, step)
            .await
    }

    async fn atomic_apply(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_delta: Option<SerializedSessionSnapshot>,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: Option<meerkat_core::types::SessionId>,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::atomic_apply(
                    &memory,
                    &runtime_id,
                    session_delta,
                    receipt,
                    input_updates,
                    session_store_key,
                )
                .await
            }
        };
        self.mutate("atomic_apply", ids, step).await
    }

    async fn load_pending_compaction_projections(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Vec<meerkat_core::CompactionProjectionIntent>, RuntimeStoreError> {
        self.call(
            "load_pending_compaction_projections",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_pending_compaction_projections(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn mark_compaction_projection_finalized(
        &self,
        runtime_id: &LogicalRuntimeId,
        projection: &meerkat_core::CompactionProjectionId,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let projection = projection.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::mark_compaction_projection_finalized(
                    &memory,
                    &runtime_id,
                    &projection,
                )
                .await
            }
        };
        self.mutate("mark_compaction_projection_finalized", ids, step)
            .await
    }

    async fn atomic_apply_with_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_delta: SerializedSessionSnapshot,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::atomic_apply_with_machine_lifecycle(
                    &memory,
                    &runtime_id,
                    session_delta,
                    receipt,
                    machine_lifecycle,
                    input_updates,
                    session_store_key,
                )
                .await
            }
        };
        self.mutate("atomic_apply_with_machine_lifecycle", ids, step)
            .await
    }

    async fn load_input_states(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Vec<InputStateRow>, RuntimeStoreError> {
        self.call(
            "load_input_states",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_input_states(&self.memory, runtime_id),
        )
        .await
    }

    async fn load_boundary_receipt(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
        sequence: u64,
    ) -> Result<Option<RunBoundaryReceipt>, RuntimeStoreError> {
        self.call(
            "load_boundary_receipt",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_boundary_receipt(
                &self.memory,
                runtime_id,
                run_id,
                sequence,
            ),
        )
        .await
    }

    async fn load_committed_boundary_receipts(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
    ) -> Result<Vec<RunBoundaryReceipt>, RuntimeStoreError> {
        self.call(
            "load_committed_boundary_receipts",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_committed_boundary_receipts(
                &self.memory,
                runtime_id,
                run_id,
            ),
        )
        .await
    }

    async fn load_input_states_with_versions(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<PreparedRecoveryInputSnapshot, RuntimeStoreError> {
        self.call(
            "load_input_states_with_versions",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_input_states_with_versions(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn load_session_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<Arc<Vec<u8>>>, RuntimeStoreError> {
        self.call(
            "load_session_snapshot",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_session_snapshot(&self.memory, runtime_id),
        )
        .await
    }

    async fn clear_session_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::clear_session_snapshot(&memory, &runtime_id)
                    .await
            }
        };
        self.mutate("clear_session_snapshot", ids, step).await
    }

    async fn replace_session_snapshot_if_current(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_current: &[u8],
        replacement: Vec<u8>,
    ) -> Result<bool, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let expected_current = expected_current.to_vec();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::replace_session_snapshot_if_current(
                    &memory,
                    &runtime_id,
                    &expected_current,
                    replacement,
                )
                .await
            }
        };
        self.mutate("replace_session_snapshot_if_current", ids, step)
            .await
    }

    async fn clear_session_snapshot_if_current(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_current: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let expected_current = expected_current.to_vec();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::clear_session_snapshot_if_current(
                    &memory,
                    &runtime_id,
                    &expected_current,
                )
                .await
            }
        };
        self.mutate("clear_session_snapshot_if_current", ids, step)
            .await
    }

    async fn is_runtime_projection_quarantined(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<bool, RuntimeStoreError> {
        self.call(
            "is_runtime_projection_quarantined",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::is_runtime_projection_quarantined(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn persist_input_state(
        &self,
        runtime_id: &LogicalRuntimeId,
        state: &InputStatePersistenceRecord,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let state = state.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::persist_input_state(
                    &memory,
                    &runtime_id,
                    &state,
                )
                .await
            }
        };
        self.mutate("persist_input_state", ids, step).await
    }

    async fn persist_input_states_atomically(
        &self,
        runtime_id: &LogicalRuntimeId,
        records: &[InputStatePersistenceRecord],
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let records = records.to_vec();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::persist_input_states_atomically(
                    &memory,
                    &runtime_id,
                    &records,
                )
                .await
            }
        };
        self.mutate("persist_input_states_atomically", ids, step)
            .await
    }

    async fn compare_and_swap_input_states_atomically(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &[StoredInputState],
        replacements: &[InputStatePersistenceRecord],
    ) -> Result<InputStateBatchCasOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let expected = expected.to_vec();
            let replacements = replacements.to_vec();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::compare_and_swap_input_states_atomically(
                    &memory,
                    &runtime_id,
                    &expected,
                    &replacements,
                )
                .await
            }
        };
        self.mutate("compare_and_swap_input_states_atomically", ids, step)
            .await
    }

    async fn compare_and_swap_input_states_atomically_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &[StoredInputState],
        replacements: &[InputStatePersistenceRecord],
        write_fence: Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedInputStateBatchCasOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let expected = expected.to_vec();
            let replacements = replacements.to_vec();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::compare_and_swap_input_states_atomically_with_fence(&memory, &runtime_id, &expected, &replacements, write_fence).await
            }
        };
        self.mutate(
            "compare_and_swap_input_states_atomically_with_fence",
            ids,
            step,
        )
        .await
    }

    async fn compare_and_swap_recovery_input_states_atomically(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: RecoveryInputSetRevision,
        mutations: &[RecoveryInputStateMutation],
    ) -> Result<InputStateBatchCasOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let mutations = mutations.to_vec();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::compare_and_swap_recovery_input_states_atomically(&memory, &runtime_id, expected_revision, &mutations).await
            }
        };
        self.mutate(
            "compare_and_swap_recovery_input_states_atomically",
            ids,
            step,
        )
        .await
    }

    async fn compare_and_swap_recovery_input_states_atomically_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: RecoveryInputSetRevision,
        mutations: &[RecoveryInputStateMutation],
        write_fence: Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedInputStateBatchCasOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let mutations = mutations.to_vec();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::compare_and_swap_recovery_input_states_atomically_with_fence(&memory, &runtime_id, expected_revision, &mutations, write_fence).await
            }
        };
        self.mutate(
            "compare_and_swap_recovery_input_states_atomically_with_fence",
            ids,
            step,
        )
        .await
    }

    async fn load_input_state(
        &self,
        runtime_id: &LogicalRuntimeId,
        input_id: &InputId,
    ) -> Result<Option<StoredInputState>, RuntimeStoreError> {
        self.call(
            "load_input_state",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_input_state(
                &self.memory,
                runtime_id,
                input_id,
            ),
        )
        .await
    }

    async fn load_input_state_by_idempotency_key(
        &self,
        runtime_id: &LogicalRuntimeId,
        key: &IdempotencyKey,
    ) -> Result<Option<ExactInputStateObservation>, RuntimeStoreError> {
        self.call(
            "load_input_state_by_idempotency_key",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_input_state_by_idempotency_key(
                &self.memory,
                runtime_id,
                key,
            ),
        )
        .await
    }

    async fn load_input_states_by_ids(
        &self,
        runtime_id: &LogicalRuntimeId,
        input_ids: &[InputId],
    ) -> Result<Vec<Option<StoredInputState>>, RuntimeStoreError> {
        self.call(
            "load_input_states_by_ids",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_input_states_by_ids(
                &self.memory,
                runtime_id,
                input_ids,
            ),
        )
        .await
    }

    async fn load_pending_terminal_owner_ids_page(
        &self,
        runtime_id: &LogicalRuntimeId,
        after: Option<&InputId>,
        limit: usize,
    ) -> Result<Vec<InputId>, RuntimeStoreError> {
        self.call(
            "load_pending_terminal_owner_ids_page",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_pending_terminal_owner_ids_page(
                &self.memory,
                runtime_id,
                after,
                limit,
            ),
        )
        .await
    }

    async fn observe_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<MachineLifecycleObservation, RuntimeStoreError> {
        self.committed_read(
            "observe_machine_lifecycle",
            Mode::ReadPinned,
            runtime_id,
            |view| Some(view.machine_lifecycle.clone()),
            <InMemoryRuntimeStore as RuntimeStore>::observe_machine_lifecycle(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn compare_and_swap_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: MachineLifecycleExpectedVersion,
        replacement: MachineLifecycleCommit,
    ) -> Result<MachineLifecycleCasOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::compare_and_swap_machine_lifecycle(
                    &memory,
                    &runtime_id,
                    expected,
                    replacement,
                )
                .await
            }
        };
        self.mutate("compare_and_swap_machine_lifecycle", ids, step)
            .await
    }

    async fn compare_and_swap_machine_lifecycle_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: MachineLifecycleExpectedVersion,
        replacement: MachineLifecycleCommit,
        write_fence: Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedMachineLifecycleCasOutcome, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::compare_and_swap_machine_lifecycle_with_fence(&memory, &runtime_id, expected, replacement, write_fence).await
            }
        };
        self.mutate("compare_and_swap_machine_lifecycle_with_fence", ids, step)
            .await
    }

    async fn load_machine_lifecycle_record(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        self.committed_read(
            "load_machine_lifecycle_record",
            Mode::ReadPinned,
            runtime_id,
            |view| Some(view.machine_lifecycle_record.clone()),
            <InMemoryRuntimeStore as RuntimeStore>::load_machine_lifecycle_record(
                &self.memory,
                runtime_id,
            ),
        )
        .await
    }

    async fn commit_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        commit: MachineLifecycleCommit,
        input_states: &[InputStatePersistenceRecord],
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let input_states = input_states.to_vec();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::commit_machine_lifecycle(
                    &memory,
                    &runtime_id,
                    commit,
                    &input_states,
                )
                .await
            }
        };
        self.mutate("commit_machine_lifecycle", ids, step).await
    }

    async fn commit_unregister_finalization(
        &self,
        runtime_id: &LogicalRuntimeId,
        finalization: crate::store::UnregisterFinalizationCommit,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::commit_unregister_finalization(
                    &memory,
                    &runtime_id,
                    finalization,
                )
                .await
            }
        };
        self.mutate("commit_unregister_finalization", ids, step)
            .await
    }

    async fn persist_ops_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        snapshot: &PersistedOpsSnapshot,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let snapshot = snapshot.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::persist_ops_lifecycle(
                    &memory,
                    &runtime_id,
                    &snapshot,
                )
                .await
            }
        };
        self.mutate("persist_ops_lifecycle", ids, step).await
    }

    async fn initialize_ops_lifecycle_if_absent(
        &self,
        runtime_id: &LogicalRuntimeId,
        candidate: &PersistedOpsSnapshot,
    ) -> Result<PersistedOpsSnapshot, RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            let candidate = candidate.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::initialize_ops_lifecycle_if_absent(
                    &memory,
                    &runtime_id,
                    &candidate,
                )
                .await
            }
        };
        self.mutate("initialize_ops_lifecycle_if_absent", ids, step)
            .await
    }

    async fn load_ops_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<PersistedOpsSnapshot>, RuntimeStoreError> {
        self.call(
            "load_ops_lifecycle",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
            <InMemoryRuntimeStore as RuntimeStore>::load_ops_lifecycle(&self.memory, runtime_id),
        )
        .await
    }

    async fn delete_ops_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        let ids = vec![runtime_id_scope(runtime_id)];
        let step = {
            let memory = self.memory.clone();
            let runtime_id = runtime_id.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::delete_ops_lifecycle(&memory, &runtime_id)
                    .await
            }
        };
        self.mutate("delete_ops_lifecycle", ids, step).await
    }

    async fn admit_direct_member_incarnation_high_water(
        &self,
        member_session_id: &str,
        candidate: &meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation,
    ) -> Result<
        meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation,
        RuntimeStoreError,
    > {
        let ids = vec![member_high_water_scope(member_session_id)];
        let step = {
            let memory = self.memory.clone();
            let member_session_id = member_session_id.to_string();
            let candidate = candidate.clone();
            async move {
                <InMemoryRuntimeStore as RuntimeStore>::admit_direct_member_incarnation_high_water(
                    &memory,
                    &member_session_id,
                    &candidate,
                )
                .await
            }
        };
        self.mutate("admit_direct_member_incarnation_high_water", ids, step)
            .await
    }

    // Mob host bindings and revocations: the adapter's own record
    // scopes, one per mob for each, with the SQLite store's semantics
    // (`runtime_mob_host_bindings` and `runtime_mob_host_revocations`): CAS
    // compares the full record bytes, an insert supersedes the mob's revoke
    // receipt in the same batch, and a revoke deletes the binding and
    // publishes its receipt together or writes nothing.

    async fn load_mob_host_binding(
        &self,
        mob_id: &str,
    ) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        let _scopes = self
            .mob_host_scopes(
                "load_mob_host_binding",
                &[mob_host_binding_scope(mob_id)],
                false,
            )
            .await?;
        Ok(lock_records(&self.mob_host).bindings.get(mob_id).cloned())
    }

    /// Every mob's binding record, read under the realm gate held exclusive:
    /// refused typed only while a binding record scope is poisoned or
    /// quarantined.
    async fn list_mob_host_bindings(&self) -> Result<Vec<(String, Vec<u8>)>, RuntimeStoreError> {
        let _gate = self.exclusive_gate("list_mob_host_bindings").await;
        self.realm
            .check_cross_scope_read_of(&[MOB_HOST_BINDING_FAMILY])
            .map_err(SpiError::into_read)?;
        Ok(lock_records(&self.mob_host)
            .bindings
            .iter()
            .map(|(mob_id, record)| (mob_id.clone(), record.clone()))
            .collect())
    }

    async fn put_mob_host_binding_if_absent(
        &self,
        mob_id: &str,
        record_json: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let binding = mob_host_binding_scope(mob_id);
        let revocation = mob_host_revocation_scope(mob_id);
        let scopes = self
            .mob_host_scopes(
                "put_mob_host_binding_if_absent",
                &[binding.clone(), revocation.clone()],
                true,
            )
            .await?;
        if lock_records(&self.mob_host).bindings.contains_key(mob_id) {
            return Ok(false);
        }
        let mut changes = BTreeMap::new();
        changes.insert(binding, Some(record_json.to_vec()));
        changes.insert(revocation, None);
        let (mob_id, record) = (mob_id.to_string(), record_json.to_vec());
        self.commit_records(scopes, changes, move |records| {
            records.revocations.remove(&mob_id);
            records.bindings.insert(mob_id, record);
        })
        .await?;
        Ok(true)
    }

    async fn compare_and_put_mob_host_binding(
        &self,
        mob_id: &str,
        expected_json: &[u8],
        next_json: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let binding = mob_host_binding_scope(mob_id);
        let scopes = self
            .mob_host_scopes(
                "compare_and_put_mob_host_binding",
                std::slice::from_ref(&binding),
                true,
            )
            .await?;
        let matches = lock_records(&self.mob_host)
            .bindings
            .get(mob_id)
            .is_some_and(|current| current.as_slice() == expected_json);
        if !matches {
            return Ok(false);
        }
        let mut changes = BTreeMap::new();
        changes.insert(binding, Some(next_json.to_vec()));
        let (mob_id, record) = (mob_id.to_string(), next_json.to_vec());
        self.commit_records(scopes, changes, move |records| {
            records.bindings.insert(mob_id, record);
        })
        .await?;
        Ok(true)
    }

    async fn delete_mob_host_binding(
        &self,
        mob_id: &str,
        expected_json: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let binding = mob_host_binding_scope(mob_id);
        let scopes = self
            .mob_host_scopes(
                "delete_mob_host_binding",
                std::slice::from_ref(&binding),
                true,
            )
            .await?;
        let matches = lock_records(&self.mob_host)
            .bindings
            .get(mob_id)
            .is_some_and(|current| current.as_slice() == expected_json);
        if !matches {
            return Ok(false);
        }
        let mut changes = BTreeMap::new();
        changes.insert(binding, None);
        let mob_id = mob_id.to_string();
        self.commit_records(scopes, changes, move |records| {
            records.bindings.remove(&mob_id);
        })
        .await?;
        Ok(true)
    }

    async fn load_mob_host_revocation(
        &self,
        mob_id: &str,
    ) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        let _scopes = self
            .mob_host_scopes(
                "load_mob_host_revocation",
                &[mob_host_revocation_scope(mob_id)],
                false,
            )
            .await?;
        Ok(lock_records(&self.mob_host)
            .revocations
            .get(mob_id)
            .cloned())
    }

    /// Every mob's revocation receipt, read under the realm gate held
    /// exclusive: refused typed only while a revocation record scope is
    /// poisoned or quarantined.
    async fn list_mob_host_revocations(&self) -> Result<Vec<(String, Vec<u8>)>, RuntimeStoreError> {
        let _gate = self.exclusive_gate("list_mob_host_revocations").await;
        self.realm
            .check_cross_scope_read_of(&[MOB_HOST_REVOCATION_FAMILY])
            .map_err(SpiError::into_read)?;
        Ok(lock_records(&self.mob_host)
            .revocations
            .iter()
            .map(|(mob_id, receipt)| (mob_id.clone(), receipt.clone()))
            .collect())
    }

    async fn revoke_mob_host_binding(
        &self,
        mob_id: &str,
        expected_binding_json: &[u8],
        receipt_json: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let binding = mob_host_binding_scope(mob_id);
        let revocation = mob_host_revocation_scope(mob_id);
        let scopes = self
            .mob_host_scopes(
                "revoke_mob_host_binding",
                &[binding.clone(), revocation.clone()],
                true,
            )
            .await?;
        let matches = lock_records(&self.mob_host)
            .bindings
            .get(mob_id)
            .is_some_and(|current| current.as_slice() == expected_binding_json);
        if !matches {
            return Ok(false);
        }
        let mut changes = BTreeMap::new();
        changes.insert(binding, None);
        changes.insert(revocation, Some(receipt_json.to_vec()));
        let (mob_id, receipt) = (mob_id.to_string(), receipt_json.to_vec());
        self.commit_records(scopes, changes, move |records| {
            records.bindings.remove(&mob_id);
            records.revocations.insert(mob_id, receipt);
        })
        .await?;
        Ok(true)
    }

    // Scoped tool grants: the adapter's own record scopes (see the module
    // documentation), with the SQLite store's semantics: CAS compares the
    // full stored row, and a write's audit rows land in its batch. Every
    // write of a subject's grants holds the subject's audit scope, so a
    // listing that holds it reads a cut no such write is inside.

    async fn load_tool_grant(&self, grant_id: &str) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        let _scopes = self
            .mob_host_scopes("load_tool_grant", &[tool_grant_scope(grant_id)], false)
            .await?;
        Ok(lock_tool_grants(&self.tool_grants)
            .grants
            .get(grant_id)
            .map(|(_, record)| record.clone()))
    }

    /// The subject's grants, from memory, under its audit scope. A grant
    /// whose scope is quarantined is not in memory, and its head, and so
    /// the subject it is filed under, is unknown: it is in no subject's
    /// answer, and [`RuntimeStore::quarantined_tool_grants`] reports it.
    async fn list_tool_grants(
        &self,
        subject_key: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, RuntimeStoreError> {
        let _scopes = self
            .mob_host_scopes(
                "list_tool_grants",
                &[tool_grant_audit_scope(subject_key)],
                false,
            )
            .await?;
        Ok(lock_tool_grants(&self.tool_grants)
            .grants
            .iter()
            .filter(|(_, (subject, _))| subject == subject_key)
            .map(|(grant_id, (_, record))| (grant_id.clone(), record.clone()))
            .collect())
    }

    /// Every quarantined grant scope, from the writer fence: no store read.
    fn quarantined_tool_grants(&self) -> Vec<QuarantinedToolGrant> {
        self.realm
            .quarantined_of(TOOL_GRANT_FAMILY)
            .into_iter()
            .map(|(id, refusal)| QuarantinedToolGrant::new(id.map(|id| id.key), refusal))
            .collect()
    }

    async fn put_tool_grant_if_absent(
        &self,
        grant_id: &str,
        subject_key: &str,
        record_json: &[u8],
        audit_rows: &[Vec<u8>],
    ) -> Result<bool, RuntimeStoreError> {
        let grant = tool_grant_scope(grant_id);
        let audit = tool_grant_audit_scope(subject_key);
        let mut scopes = self
            .mob_host_scopes(
                "put_tool_grant_if_absent",
                &[grant.clone(), audit.clone()],
                true,
            )
            .await?;
        if lock_tool_grants(&self.tool_grants)
            .grants
            .contains_key(grant_id)
        {
            return Ok(false);
        }
        let mut changes = BTreeMap::new();
        changes.insert(
            grant,
            vec![
                (
                    RECORD_ENTRY.to_string(),
                    Some(Arc::new(record_json.to_vec())),
                ),
                (
                    TOOL_GRANT_SUBJECT_ENTRY.to_string(),
                    Some(Arc::new(subject_key.as_bytes().to_vec())),
                ),
            ],
        );
        if !audit_rows.is_empty() {
            self.ensure_tool_grant_audit_loaded(&mut scopes, subject_key, true)
                .await?;
            changes.insert(
                audit,
                self.tool_grant_audit_entries(subject_key, audit_rows),
            );
        }
        let (grant_id, subject, record, rows) = (
            grant_id.to_string(),
            subject_key.to_string(),
            record_json.to_vec(),
            audit_rows.to_vec(),
        );
        self.commit_tool_grants(scopes, changes, move |records| {
            if !rows.is_empty() {
                records
                    .audit
                    .entry(subject.clone())
                    .or_default()
                    .extend(rows);
            }
            records.grants.insert(grant_id, (subject, record));
        })
        .await?;
        Ok(true)
    }

    async fn compare_and_put_tool_grant(
        &self,
        grant_id: &str,
        subject_key: &str,
        expected_json: &[u8],
        next_json: &[u8],
        audit_rows: &[Vec<u8>],
    ) -> Result<bool, RuntimeStoreError> {
        let grant = tool_grant_scope(grant_id);
        let audit = tool_grant_audit_scope(subject_key);
        let mut scopes = self
            .mob_host_scopes(
                "compare_and_put_tool_grant",
                &[grant.clone(), audit.clone()],
                true,
            )
            .await?;
        let matches = lock_tool_grants(&self.tool_grants)
            .grants
            .get(grant_id)
            .is_some_and(|(subject, record)| {
                subject == subject_key && record.as_slice() == expected_json
            });
        if !matches {
            return Ok(false);
        }
        let mut changes = BTreeMap::new();
        changes.insert(
            grant,
            vec![(RECORD_ENTRY.to_string(), Some(Arc::new(next_json.to_vec())))],
        );
        if !audit_rows.is_empty() {
            self.ensure_tool_grant_audit_loaded(&mut scopes, subject_key, true)
                .await?;
            changes.insert(
                audit,
                self.tool_grant_audit_entries(subject_key, audit_rows),
            );
        }
        let (grant_id, subject, record, rows) = (
            grant_id.to_string(),
            subject_key.to_string(),
            next_json.to_vec(),
            audit_rows.to_vec(),
        );
        self.commit_tool_grants(scopes, changes, move |records| {
            if !rows.is_empty() {
                records
                    .audit
                    .entry(subject.clone())
                    .or_default()
                    .extend(rows);
            }
            records.grants.insert(grant_id, (subject, record));
        })
        .await?;
        Ok(true)
    }

    async fn append_tool_grant_audit(
        &self,
        subject_key: &str,
        audit_rows: &[Vec<u8>],
    ) -> Result<(), RuntimeStoreError> {
        if audit_rows.is_empty() {
            return Ok(());
        }
        let audit = tool_grant_audit_scope(subject_key);
        let mut scopes = self
            .mob_host_scopes(
                "append_tool_grant_audit",
                std::slice::from_ref(&audit),
                true,
            )
            .await?;
        self.ensure_tool_grant_audit_loaded(&mut scopes, subject_key, true)
            .await?;
        let mut changes = BTreeMap::new();
        changes.insert(
            audit,
            self.tool_grant_audit_entries(subject_key, audit_rows),
        );
        let (subject, rows) = (subject_key.to_string(), audit_rows.to_vec());
        self.commit_tool_grants(scopes, changes, move |records| {
            records.audit.entry(subject).or_default().extend(rows);
        })
        .await
    }

    async fn read_tool_grant_audit(
        &self,
        subject_key: &str,
        after: Option<u64>,
        limit: usize,
    ) -> Result<Vec<(u64, Vec<u8>)>, RuntimeStoreError> {
        let audit = tool_grant_audit_scope(subject_key);
        let mut scopes = self
            .mob_host_scopes("read_tool_grant_audit", std::slice::from_ref(&audit), false)
            .await?;
        self.ensure_tool_grant_audit_loaded(&mut scopes, subject_key, false)
            .await?;
        let first = after.map_or(0, |after| after.saturating_add(1));
        Ok(lock_tool_grants(&self.tool_grants)
            .audit
            .get(subject_key)
            .map(|rows| {
                rows.iter()
                    .zip(0_u64..)
                    .filter(|(_, sequence)| *sequence >= first)
                    .take(limit)
                    .map(|(row, sequence)| (sequence, row.clone()))
                    .collect()
            })
            .unwrap_or_default())
    }
}
