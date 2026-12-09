//! [`SpiRuntimeStore`]: the in-memory runtime store's semantics, written
//! through to a host store before every answer.
//!
//! Every method runs the in-memory store's own implementation
//! ([`InMemoryRuntimeStore`], WholeBlobV1) under the locks of the scopes
//! its arguments name, inside a change capture ([`journal::capture`]):
//!
//! 1. take the realm gate shared (cross-scope reads take it exclusive,
//!    waiting outside its queue while a commit settles slowly, see
//!    `SpiRuntimeStore::exclusive_gate`);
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
    ArmedScopes, ScopeCell, ScopeDelta, ScopeFamily, ScopeGuard, ScopeId, ScopeState, SpiRealm,
};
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
/// settle tries the gate again, and how long it stays out of the queue
/// after its own bound passed, so that the calls queued behind it start
/// ([`SpiRuntimeStore::exclusive_gate`]).
const SLOW_SETTLE_RETRY: std::time::Duration = std::time::Duration::from_millis(50);

/// A cross-scope read's first bound on its time in the gate's queue, in the
/// host's declared longest commits
/// ([`meerkat_core::host_store::FenceTiming::max_commit_latency`]).
/// While the read is queued no other call of the store starts. Its cost: a
/// call inside that does not return holds every other call back for this
/// long in the first round. Below one, the read would leave the queue while
/// a healthy commit inside can still end, and need more rounds for nothing.
const GATE_QUEUE_FIRST_BOUND_COMMITS: u32 = 1;

/// The factor by which that bound grows from one round to the next. A round
/// that did not get the gate is followed by a longer one, so that calls
/// inside that take longer than a commit (queued for one scope behind
/// another call's commit, or loading a scope) are outlasted within a few
/// rounds, and the read answers. Its cost: round by round it lengthens the
/// time one call inside that does not return holds the other calls back.
const GATE_QUEUE_BOUND_GROWTH: u32 = 2;

/// The longest round, in first bounds. Its cost is the worst case: with a
/// call inside that never returns, every other call of the store waits at
/// most this long before it starts (eight seconds with the default declared
/// commit of two), in every round, and the read itself waits until that
/// call returns. Higher, the read outlasts longer chains of calls inside;
/// lower, the others wait less and the read gives way sooner under steady
/// overlap.
const GATE_QUEUE_BOUND_CAP_ROUNDS: u32 = 4;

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

/// What the open read of one runtime, nothing of it installed yet: its
/// locked scope, its pinned entries, and its body when recovery must act on
/// it.
struct RuntimeAtBoot {
    /// The runtime's place in the claim (key order), the order the open
    /// installs the runtimes in.
    index: usize,
    state: ScopeGuard,
    pinned: BTreeMap<String, Arc<Vec<u8>>>,
    /// The body, loaded when recovery must act on the runtime.
    body: Option<BTreeMap<String, Arc<Vec<u8>>>>,
    /// Without a body: whether the head predates the ops fold
    /// ([`head_predates_ops_fold`]).
    unfolded: bool,
}

/// Read one runtime for the open: lock its scope, read its pinned entries
/// (a chunked one from the host), and load its body when recovery must act
/// on it. Nothing goes to memory and the scope is not marked loaded, so a
/// read that fails or is dropped leaves the scope as the listing left it.
/// The scope stays locked across the host reads, as every call's does; no
/// read here waits for another lock while it holds it. The cell is locked
/// directly and its guard is dropped where the open drops it: the store does
/// not exist yet, so no call can be queued for the scope. `None` for a
/// quarantined runtime: the open's listing quarantined it (the read is
/// skipped), or a read here met a typed conflict and quarantined it; its
/// calls refuse typed, and the open goes on.
async fn read_runtime_at_boot(
    realm: &SpiRealm,
    index: usize,
    cell: Arc<ScopeCell>,
) -> Result<Option<RuntimeAtBoot>, SpiError> {
    let mut state = cell.lock_owned().await;
    if state.quarantine().is_some() {
        return Ok(None);
    }
    let pinned = match realm.pinned_values(&mut state).await {
        Ok(pinned) => pinned,
        Err(SpiError::ScopeQuarantined { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let (body, unfolded) = if needs_body_at_boot(&pinned)? {
        match realm.load_body(&mut state).await {
            Ok(body) => (Some(body), false),
            Err(SpiError::ScopeQuarantined { .. }) => return Ok(None),
            Err(error) => return Err(error),
        }
    } else {
        (None, head_predates_ops_fold(&pinned)?)
    };
    Ok(Some(RuntimeAtBoot {
        index,
        state,
        pinned,
        body,
        unfolded,
    }))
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
        realm.check_realm()?;
        let memory = InMemoryRuntimeStore::new_journaled();
        // The open locks the cells of the families it claims directly, here
        // and in `read_runtime_at_boot`, and drops each guard where it
        // stands. No call can name these scopes before the store exists, so
        // none is queued for them and none of these drops hands a scope on
        // (see `super::handoff`).
        for cell in realm.claim(KEY_BINDING_FAMILY)? {
            let mut state = cell.lock().await;
            let Some(pinned) = record_at_boot(&realm, &mut state).await? else {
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
            let Some(pinned) = record_at_boot(&realm, &mut state).await? else {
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
                let Some(pinned) = record_at_boot(&realm, &mut state).await? else {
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
            let Some(pinned) = record_at_boot(&realm, &mut state).await? else {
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
        let reader: &SpiRealm = &realm;
        let reads = realm
            .claim(RUNTIME_FAMILY)?
            .into_iter()
            .enumerate()
            .map(move |(index, cell)| read_runtime_at_boot(reader, index, cell));
        let mut runtimes: Vec<RuntimeAtBoot> = futures::stream::iter(reads)
            .buffer_unordered(BOOT_LOAD_CONCURRENCY)
            .try_filter_map(|runtime| async move { Ok(runtime) })
            .try_collect()
            .await?;
        runtimes.sort_unstable_by_key(|runtime| runtime.index);
        for RuntimeAtBoot {
            mut state,
            pinned,
            body,
            unfolded,
            ..
        } in runtimes
        {
            let scope = TouchScope::Runtime(state.id().key.clone());
            memory
                .journal_import(&scope, &pinned)
                .await
                .map_err(memory_error)?;
            if let Some(body) = body {
                memory
                    .journal_import(&scope, &body)
                    .await
                    .map_err(memory_error)?;
                state.mark_loaded();
            } else if unfolded {
                unfolded_heads.insert(state.id().key.clone());
            }
        }
        Ok(Self {
            realm,
            memory,
            gate: Arc::new(RwLock::new(())),
            mob_host: Arc::new(StdMutex::new(records)),
            tool_grants: Arc::new(StdMutex::new(tool_grants)),
            unfolded_heads: Arc::new(StdMutex::new(unfolded_heads)),
            #[cfg(any(test, feature = "test-support"))]
            armed_callers: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            armed_park: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            armed_parked: Arc::default(),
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

    /// The realm this store commits through.
    #[must_use]
    pub fn realm(&self) -> &Arc<SpiRealm> {
        &self.realm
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
            #[cfg(any(test, feature = "test-support"))]
            armed_callers: Arc::clone(&self.armed_callers),
            #[cfg(any(test, feature = "test-support"))]
            armed_park: Arc::clone(&self.armed_park),
            #[cfg(any(test, feature = "test-support"))]
            armed_parked: Arc::clone(&self.armed_parked),
        }
    }

    /// Lock `ids` for one call: the gate shared, the self-fence (for a
    /// change, again after the lock waits), the locks, the poison checks,
    /// and each scope's body loaded when `bodies` asks. The gate travels
    /// with the scopes. Nothing is armed yet: dropping this future, or its
    /// answer, changes nothing. `holder` is the name a call that waits for
    /// one of these scopes is told.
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
        let gate = self.shared_gate().await;
        // The share is with the scopes from here on: a call dropped while it
        // waits below lets it go as a call that ends does.
        let mut scopes = ArmedScopes::new(Arc::clone(&self.realm), Vec::new()).hold(gate);
        if mutate {
            self.realm.ensure_lease().await.map_err(refuse)?;
        } else {
            self.realm.check_realm().map_err(refuse)?;
        }
        scopes.lock_for(holder, ids).await;
        for guard in scopes.guards_mut() {
            self.realm.check_scope(guard).map_err(refuse)?;
            if bodies {
                self.ensure_loaded(guard).await.map_err(refuse)?;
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
    /// that has the gate whole or waits to have it.
    async fn shared_gate(&self) -> tokio::sync::OwnedRwLockReadGuard<()> {
        let taken = self.realm.handoff().try_or_queue(
            || Arc::clone(&self.gate).try_read_owned().ok(),
            || LockKey::gate(&self.gate),
        );
        match taken {
            Ok(share) => share,
            Err(queued) => {
                let wait = GateShareWait::new(self.realm.handoff(), &self.gate);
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
            if let Ok(state) = find(scopes.guards_mut(), &id)
                && state.is_loaded()
                && self.memory.journal_archived_idle(&runtime_id).await
            {
                self.memory.journal_evict_body(&runtime_id).await;
                state.unload();
            }
        }
        result
    }

    /// Take the gate exclusive for a cross-scope read without holding back
    /// every other call behind a slow settle.
    ///
    /// The gate is a first-in-first-out lock: an exclusive waiter in its
    /// queue lets no new shared holder in, and a call holds the gate shared
    /// until its batch settles, for as long as the commit retry budget. So
    /// the read takes the gate at once when it is free. While no commit
    /// settles slowly ([`SpiRealm::slow_settles`]) it queues as before, and
    /// leaves the queue if one turns slow meanwhile. While one does, it waits
    /// outside the queue and tries again whenever the count changes, and
    /// every [`SLOW_SETTLE_RETRY`], since a slow settle of another adapter
    /// on the realm does not hold this gate. The read still runs only with
    /// the gate exclusive: no call is between its change of memory and its
    /// settle, so it never reads a batch whose outcome is unknown.
    ///
    /// A call inside the gate that is in no commit is not a slow settle,
    /// however long it stays: it may be queued for its scope behind another
    /// call, or loading a scope, or it may not return at all. So the read
    /// also bounds its own time in the queue. At the bound it leaves the
    /// queue, the calls queued behind it start, and after
    /// [`SLOW_SETTLE_RETRY`] it queues again with a longer bound
    /// ([`GATE_QUEUE_FIRST_BOUND_COMMITS`], [`GATE_QUEUE_BOUND_GROWTH`],
    /// [`GATE_QUEUE_BOUND_CAP_ROUNDS`]). Nothing is refused: the read waits
    /// until the calls inside have returned, and other calls wait at most
    /// one round.
    ///
    /// While it is in the gate's queue the read is counted in the realm's
    /// hand-over record ([`super::handoff`]); leaving the queue drops that
    /// wait, on the release thread when calls are queued behind it.
    ///
    /// `name` is the calling method's: the record keeps it as the call that
    /// has the gate whole, or waits to have it, and a call that waits for a
    /// share is told it. The read's own wait, over all its rounds, is
    /// reported when it lasts, with the call inside the gate that has held
    /// a scope longest.
    async fn exclusive_gate(&self, name: &'static str) -> WholeGate {
        let taken = self.realm.handoff().try_whole(&self.gate, name, || {
            Arc::clone(&self.gate).try_write_owned().ok()
        });
        if let Some(gate) = taken {
            return self.whole(gate);
        }
        let rounds = async {
            let mut slow = self.realm.slow_settles();
            // Once the settle count can change no more, only the read's own
            // bound takes it out of the queue.
            let mut settles_gone = false;
            let first_bound =
                self.realm.timing().max_commit_latency() * GATE_QUEUE_FIRST_BOUND_COMMITS;
            let longest_bound = first_bound * GATE_QUEUE_BOUND_CAP_ROUNDS;
            let mut bound = first_bound;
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
                    let left = tokio::select! {
                        biased;
                        gate = &mut wait => return self.whole(gate),
                        // A settle turned slow. The watch's guard stays inside
                        // this future (it is not `Send`).
                        gone = async { slow.wait_for(|count| *count > 0).await.is_err() },
                            if !settles_gone => LeftQueue::SlowSettle { gone },
                        () = tokio::time::sleep(bound) => LeftQueue::BoundPassed,
                    };
                    // Out of the queue: the calls queued behind this read start.
                    drop(wait);
                    match left {
                        LeftQueue::SlowSettle { gone } => settles_gone = gone,
                        LeftQueue::BoundPassed => {
                            tokio::time::sleep(SLOW_SETTLE_RETRY).await;
                            bound = (bound * GATE_QUEUE_BOUND_GROWTH).min(longest_bound);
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
        let wait = GateWholeWait::new(self.realm.handoff(), &self.gate);
        meerkat_core::slow_await::warn_if_slow(
            &wait,
            GATE_WHOLE_WAIT_STEP,
            Box::pin(async {
                let whole = rounds.await;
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
    /// ([`SpiRealm::check_cross_scope_read_of`]). `name` is the calling
    /// method's, as for [`Self::exclusive_gate`].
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
        // The import holds the in-memory lock without awaiting: it lands
        // whole or not at all, so a dropped call leaves the scope unloaded.
        if let Err(error) = self.memory.journal_import(&scope, &body).await {
            let cause = format!("its body did not import: {error}");
            self.realm
                .poison_scope(state, ScopePoisonCause::ImportFailed, &cause);
            return Err(memory_error(error));
        }
        state.mark_loaded();
        // Memory now holds the runtime's full facts, its ops lifecycle
        // snapshot among them: the scan reads them there instead of failing
        // closed on its head.
        if let TouchScope::Runtime(runtime_id) = &scope {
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
            let delta = if guard.wants_full_image() {
                ScopeDelta::Full(
                    self.memory
                        .journal_export_full(&scope)
                        .await
                        .map_err(memory_error)?,
                )
            } else {
                ScopeDelta::Changes(changes_of(guard, export))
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
    /// [`Self::call`].
    async fn mob_host_scopes(
        &self,
        name: &'static str,
        ids: &[ScopeId],
        mutate: bool,
    ) -> Result<ArmedScopes, RuntimeStoreError> {
        let refuse = |error: SpiError| {
            if mutate {
                error.into_write()
            } else {
                error.into_read()
            }
        };
        let gate = self.shared_gate().await;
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
}

/// Why a cross-scope read left the gate's queue without the gate.
enum LeftQueue {
    /// A commit settles slowly; `gone` when the count can change no more.
    SlowSettle { gone: bool },
    /// The read's own bound on its time in the queue passed.
    BoundPassed,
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
        self.call(
            "load_whole_blob_store_authority",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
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
        self.call(
            "load_session_boundary_authority",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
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
        self.call(
            "load_session_resume_observation",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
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
        self.call("load_runtime_session_catalog_entry", Mode::ReadPinned, vec![runtime_id_scope(runtime_id)], <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_runtime_session_catalog_entry(&self.memory, runtime_id)).await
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
        self.call(
            "load_committed_whole_blob_bytes",
            Mode::Read,
            vec![runtime_id_scope(runtime_id)],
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
        self.call("load_committed_whole_blob_snapshot", Mode::Read, vec![runtime_id_scope(runtime_id)], <InMemoryRuntimeStore as RuntimeSessionAuthorityOps>::load_committed_whole_blob_snapshot(&self.memory, runtime_id)).await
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
    /// scope does: it is poisoned, or quarantined.
    fn refuses_runtime_until_reopen(&self, runtime_id: &LogicalRuntimeId) -> bool {
        self.realm.realm_poisoned().is_some()
            || self.realm.scope_refused(&runtime_id_scope(runtime_id))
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
        if self.realm.scope_refused(&runtime_id_scope(runtime_id)) {
            return Ok(true);
        }
        Ok(self
            .list_runtimes_with_recovery_work()
            .await?
            .contains(runtime_id))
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
        self.call(
            "observe_machine_lifecycle",
            Mode::ReadPinned,
            vec![runtime_id_scope(runtime_id)],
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
        self.call(
            "load_machine_lifecycle_record",
            Mode::ReadPinned,
            vec![runtime_id_scope(runtime_id)],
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
