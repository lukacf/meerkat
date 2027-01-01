//! One realm over a host store: the fence, the lease, the scopes and the
//! commit engine every host store adapter of the process shares.
//!
//! A process opens ONE [`SpiRealm`] per realm: it acquires the fence,
//! renews it, keeps the local lease clock, lists every head once, and owns
//! the per-scope journal state. The runtime adapter
//! ([`super::SpiRuntimeStore`]) and the mob adapter (in meerkat-mob) both
//! commit through it, so the second adapter never fences out the first.
//!
//! # Concurrency
//!
//! There is no realm-wide lock on the commit path. Each scope has its own
//! async mutex ([`ScopeCell`]); a call locks the cells of the scopes it
//! touches, in [`ScopeId`] order, and holds them across its host commit, so
//! no other call observes a scope's state before the host acknowledged it.
//! Adapters add a realm gate on top (shared for single-scope calls,
//! exclusive for cross-scope reads); the realm itself never serializes two
//! scopes' commits. A commit that settles slowly counts in
//! `SpiRealm::slow_settles` while it does, and so does one that waits for a
//! stopped writer before its first batch, so an exclusive waiter can step
//! out of such a gate's queue instead of holding back every later call.
//!
//! # Fencing
//!
//! The realm keeps the writer rules of [`meerkat_core::host_store`]. Their
//! lifecycle facts (the writer's phase, the token it commits with, the grant
//! it has not installed, the acquires it gave up on, the holder it waits out,
//! and why it stopped or lost the realm) belong to the realm's
//! `HostStoreWriterFenceMachine` ([`super::writer_fence`]): the realm reports
//! each store answer and each fact of its clock as an input, and does what
//! the machine decides.
//!
//! - Open acquires with [`AcquireMode::Exclusive`] by default: a live holder
//!   answers [`SpiError::Held`] with what remains of its lease. After an
//!   acquire that superseded a live holder (a takeover), the open waits out
//!   [`FenceGrant::superseded_lease`](meerkat_core::host_store::FenceGrant)
//!   before the realm serves anything.
//! - A background task starts a renew once per the host's renew interval
//!   ([`HostStore::fence_timing`]), on a fixed period, and a renew slower
//!   than the interval counts as failed, so renew starts stay one interval
//!   apart. A fenced out answer poisons the realm; any other failed renew,
//!   or a window seen closed, STOPS the writer, and a stopped writer never
//!   resumes on a later renew: it re-acquires the fence (exclusive; its own
//!   still-recorded lease is superseded), resumes only when a fresh listing
//!   shows no batch it did not write, and renews once with the new token
//!   before it does. Another live holder, or a foreign batch, poisons the
//!   realm. Renews and re-acquires never overlap, and a re-acquire runs on
//!   a task of its own, so a dropped caller never leaves a granted token
//!   unrecorded. A grant whose listing fails stays this writer's own: the
//!   next re-acquire meets it as the holder and takes its lease over. A
//!   re-acquire compares only with what the open's listing installed: the
//!   open holds the gate a re-acquire takes until that listing is in place,
//!   and the re-acquire of a realm whose open failed before it neither
//!   acquires nor lists. Both listings run after their acquire returned,
//!   once per grant: the four scope kinds at once, each kind's pages in
//!   order, and a failed page fails the whole listing.
//! - **An acquire the realm gave up on** (it runs under the realm's acquire
//!   timeout) may still be granted by a store that completes a request its
//!   caller dropped: a token this writer never recorded then holds the fence.
//!   So while an acquire of this writer timed out since its last grant, a
//!   holder it does not know may be its own: it waits out that holder's
//!   recorded lease, making no acquire before it ends, and acquires again.
//!   The same holder still holding after that end, its lease moved later by
//!   more than one renew interval, renewed it, and only a live writer
//!   renews: that poisons the realm, as a foreign batch in the listing does.
//!   One whose lease did not move was renewed by nobody (a store that answers
//!   the remaining lease rounded down makes the recorded end early): it is
//!   waited out again. A remaining lease is capped at the declared lease.
//!   With no timed-out acquire, an unknown holder poisons at once.
//! - **Token order:** a re-acquire's grant must answer a token above the one
//!   the writer holds, as every grant must answer a token above every earlier
//!   one. A grant at or below it breaks the store's token order: the realm is
//!   poisoned with a cause that names the store, not another writer.
//! - **Self-fence on the local clock:** a mutation runs only while the last
//!   renew did not fail and the last successful acquire or renew *started*
//!   less than the lease minus the host-declared margin ago
//!   ([`FenceTiming::self_fence_window`]). The realm is the process's
//!   [`SelfFence`]: the run loop reads the same window right before each
//!   model call and each tool dispatch. Otherwise the call re-acquires
//!   first, and refuses when that fails; a dispatch waits for that
//!   re-acquire for at most [`SpiRealm::dispatch_wait_bound`] (one
//!   self-fence window plus the re-acquire's own timeouts,
//!   [`SelfFence::dispatch_window`]). In the steady state this is a local
//!   clock read: no store I/O is added to a round.
//!   A commit checks once more before its first batch
//!   ([`SpiRealm::commit`]). Memory changed by then, so a failure there
//!   poisons the call's scopes; a re-acquire that fails without showing
//!   another writer is therefore waited out first, the commit checking
//!   again when a re-acquire resumes the writer and once per renew interval
//!   otherwise, for at most the commit retry budget.
//!   Every per-round commit of a run (commits A and B) is such a mutation,
//!   so a writer past its window dispatches no tool and makes no model call
//!   after its next commit point.
//!
//! # Failure
//!
//! A batch that is refused, or whose outcome stays unknown after the retry
//! budget, poisons every scope it touched: the process may hold state the
//! host does not, so those scopes refuse every later call until the scope
//! is recovered (below) or the process reopens the realm. A fence loss
//! poisons the whole realm. An unknown
//! outcome is always settled (by retrying the same batch, or by reading the
//! head's commit id) before a scope's next version is written, and a
//! poisoned scope writes no next version at all. Each send requires the
//! realm to hold its fence and the token's self-fence window to be open.
//! A failed renew closes it immediately. A settle still unknown when the
//! window closes stops there, typed ([`SpiError::UnsettledAtFenceWindow`]),
//! and poisons its scopes like any batch whose outcome stays unknown. A
//! settle whose retry budget runs out first stops typed as well
//! ([`SpiError::UnsettledPastRetryBudget`]). A
//! batch whose outcome stays unknown is remembered as such, so a later
//! re-acquire does not read it as another writer's. So is a batch whose call
//! was dropped while the host held it (the call's task ended with its
//! runtime): a batch is remembered from before it is handed to the host
//! until the host acknowledges it. The realm keeps every
//! poisoned scope with its cause ([`SpiRealm::poisoned_scopes`]), and a read
//! across many scopes refuses only while a scope of a family it reads is
//! poisoned ([`SpiRealm::check_cross_scope_read_of`]).
//!
//! # Recovery
//!
//! A poisoned scope is served again without a reopen once what the host
//! holds for it is final. That is so while the
//! writer is live under a token above the one it held when the scope was
//! poisoned: it stopped and acquired its fence again since, and from that
//! acquire on no batch it sent before can land, so the host shows the batch
//! in doubt or never will. The adapter then drops what the process holds
//! for the scope, takes what the host holds, and the scope's writer
//! generation advances: a handle stamped with an earlier generation is
//! refused ([`SpiError::StaleGeneration`]), so nothing built on the
//! dropped state writes on.
//!
//! Only a poison a reload lifts is recovered: a commit whose plan or
//! preparation failed after memory changed, a batch the host refused or
//! whose outcome stayed unknown, a call dropped while its change was armed.
//! A scope whose body did not import, one a call changed outside the scopes
//! it locked, one an adapter reported a broken rule for, a quarantined
//! scope, and every scope of a lost realm stay refused until a reopen.
//! While its writer never stops, a scope stays refused too: the writer
//! still holds the token the scope was poisoned under, and a batch in doubt
//! under that token may still land.
//!
//! # Containment
//!
//! A store that meets obligation 4 at load answers a typed conflict for a
//! scope two batches hold one version of, and its listings report such a
//! scope per scope ([`HeadPage::conflicts`]). The realm quarantines that
//! scope instead of failing: the open records each conflict its listing
//! reports and opens the rest, and a load that meets a conflict records it
//! then (a chunk's conflict under the chunk's name and under its owner's
//! key). A quarantined scope is never in the baseline a re-acquire compares
//! with. It refuses every call ([`SpiError::ScopeQuarantined`], whose cause
//! names each conflicted incarnation and the repair), every read across its
//! family refuses typed while it is quarantined, and the reads that list
//! runtimes name it, or refuse typed while they cannot name it
//! ([`SpiRealm::quarantined_scopes`] lists every one). A
//! re-acquire's listing must show each recorded conflict unchanged, its
//! version and, where both sides name them, its commit ids, and no other: a
//! conflict on another scope, a recorded one listed among the heads, or one
//! missing from both lists is a batch this writer did not write, and the
//! realm is lost. Only a repair in the store, then a reopen, lifts a
//! quarantine.
//!
//! Which scopes are poisoned or quarantined, and why, is the writer fence
//! machine's: a scope is usable, poisoned or quarantined, never both, and
//! the first classification stands until the machine recovers a poisoned
//! scope, which is usable again from then on; a quarantine stands for the
//! life of an open. The realm reports
//! each decision as an input, keeps the texts, and caches each scope's
//! classification on its cell, written under the cell's lock when the cell
//! is created, in the call that classified the scope, and in the call that
//! recovered it. Lock order: a
//! scope's lock, then the cells lock, then the writer fence's; the claimed
//! lock, then the cells lock, then the writer fence's.
//!
//! # Cancellation
//!
//! An adapter call changes memory before its batch commits, and its future
//! can be dropped at any await. Adapters hold their locked scopes in an
//! [`ArmedScopes`]: dropped while armed (the in-memory change has started
//! and its batch is not handed off), it poisons them. The commit runs on a
//! task that owns the scopes, so once handed off it lands and is adopted,
//! or poisons, whether or not the caller still waits. A body counts as
//! loaded only once the adapter installed it in memory.

use std::any::{Any, TypeId};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

// The realm's clock: the lease window, the re-acquire's anchors and the
// commit retry budget. Tokio's instant is the system's monotonic clock, and
// the clock of the realm's own timers, so a test that pauses tokio's clock
// sees the window close and the budget run out as its timers advance.
use tokio::time::Instant;

use meerkat_core::host_store::{
    AcquireMode, CommitBatch, CommitId, FenceGrant, FenceTiming, FenceToken, HeadPage, HostStore,
    HostStoreError, MAX_BATCH_BYTES, MAX_ROW_BYTES, Row, RowIndex, ScopeConflict, ScopeHead,
    ScopeKind, ScopeName, ScopeRef, ScopeUpdate, ScopeVersion, SelfFence, SelfFenceWindow,
    SessionDocumentLayout,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

use super::SpiError;
use super::codec::{
    self, CHUNK_TAG, ChunkHeadV1, ChunkRef, FORMAT_V1, PinnedV1, RowOp, ScopeHeadV1, WindowV1,
};
use super::handoff::{HandoffRecord, ScopeWait};
use super::writer_fence::{
    HostStoreWriterFenceEffect as FenceEffect, HostStoreWriterFenceInput as FenceInput,
    HostStoreWriterFenceMachineAuthority, HostStoreWriterFenceMachineMutator,
    HostStoreWriterFencePhase as FencePhase, ScopePoisonCause, WriterFenceAcquireOutcome,
    WriterFenceAcquireStep, WriterFenceListingOutcome, WriterFenceLostCause, WriterFenceRefusal,
    WriterFenceRenewOutcome, WriterFenceStopCause,
};
use crate::store::RefusedScope;

/// A row entry value larger than this goes to a chunk scope.
pub const INLINE_VALUE_LIMIT: usize = 256 * 1024;

/// A pinned (head) value larger than this goes to a chunk scope.
pub const PINNED_INLINE_LIMIT: usize = 32 * 1024;

/// A head is kept below this; larger inline pinned values move to chunks.
pub const HEAD_LIMIT: usize = 256 * 1024;

/// The most head and row bytes the journal puts in one batch, leaving the
/// rest of [`MAX_BATCH_BYTES`] as margin.
pub const BATCH_BUDGET: usize = MAX_BATCH_BYTES - 512 * 1024;

/// Chunk rows written per batch.
pub const CHUNK_ROWS_PER_BATCH: usize = 7;

/// A checkpoint (the host store reference's re-base) is written once the rows
/// appended since the last one pass
/// `max(CHECKPOINT_FACTOR x live bytes, CHECKPOINT_MIN_BYTES)`: the
/// scope's next commit that carries its full image appends a reset and every
/// live row entry, and drops every earlier row, in one batch. A scope's
/// visible rows therefore stay within that threshold plus its last commit's
/// rows. After a checkpoint the counter starts at the image's own bytes, so
/// at least three times the live bytes are appended before the next one: a
/// checkpoint adds at most about a third to the row bytes a scope writes.
pub const CHECKPOINT_FACTOR: u64 = 4;

/// The least row bytes appended between two checkpoints (see
/// [`CHECKPOINT_FACTOR`]). It bounds the superseded rows of a scope whose
/// live entries are small but rewritten whole on every commit (a runtime's
/// ops lifecycle snapshot is rewritten on every terminal operation
/// transition): such a scope keeps at most this many row bytes plus its last
/// commit's. 4 MiB before 0.9.7; the format is unchanged, and every release
/// reads a scope checkpointed at either value.
pub const CHECKPOINT_MIN_BYTES: u64 = 256 * 1024;

/// Rows read per host call when loading.
pub(crate) const READ_PAGE_ROWS: usize = 16;

/// The most heads one `list_heads` call asks for, when the realm opens and
/// when a stopped writer re-acquires. A listing visits every scope the realm
/// holds, archived sessions and chunk scopes included, and a store's cost is
/// often per call, so a page is large: the calls of a listing are
/// `ceil(scopes / LIST_PAGE_HEADS)` per kind, at least one. A store may
/// answer fewer heads with `next` set, and the listing reads on from there.
/// A page of typical runtime heads (a few KiB each) is a few MiB; each head
/// stays under [`HEAD_LIMIT`]. 256 before 0.9.7; no stored format depends on
/// it.
pub(crate) const LIST_PAGE_HEADS: usize = 2048;

/// Values at least this large keep their allocation in the stamp, so an
/// unchanged value (the same allocation) is recognized without hashing.
pub(crate) const SHARED_STAMP_MIN: usize = 64 * 1024;

/// The scope kinds a boot lists.
const LISTED_KINDS: [ScopeKind; 4] = [
    ScopeKind::Session,
    ScopeKind::Identity,
    ScopeKind::Mob,
    ScopeKind::Record,
];

/// How a realm opens and how long it retries. The fence timing (renew
/// interval, lease, self-fence window) is the host's own
/// ([`HostStore::fence_timing`]).
#[derive(Debug, Clone)]
pub struct SpiRealmConfig {
    /// How the open acquires the fence.
    pub acquire: AcquireMode,
    /// How long one renew may take before it counts as failed. The realm
    /// holds renews to at most the host's renew interval: a slower
    /// renew would push the next renew's start more than one interval past
    /// the last.
    pub renew_timeout: Duration,
    /// How long an unknown or unavailable commit is retried before the
    /// scopes it touched are poisoned. A failed renew or the end of the
    /// token's self-fence window prevents further attempts even within
    /// this budget (see [`SelfFence::window`]).
    pub commit_retry_budget: Duration,
}

impl Default for SpiRealmConfig {
    fn default() -> Self {
        Self {
            acquire: AcquireMode::Exclusive,
            renew_timeout: Duration::from_secs(5),
            commit_retry_budget: Duration::from_secs(30),
        }
    }
}

/// A family of journaled scopes: its tag (the scope name prefix), its kind,
/// and the entry groups it keeps in the head (pinned: readable at boot
/// without loading the body).
///
/// A tag names one family in a realm. A scope's name starts with its
/// family's tag and a `:`, so a tag never contains `:`. Core never uses a
/// tag that starts with `x` or `mx`: a layer above Core that keeps scopes of
/// its own in the realm ([`SpiRealm::claim`], [`SpiRealm::commit`]) names its
/// families with those prefixes, and no family a later Core release adds can
/// take one of its tags.
#[derive(Debug, Clone, Copy)]
pub struct ScopeFamily {
    pub tag: &'static str,
    pub kind: ScopeKind,
    pub pinned: &'static [&'static str],
}

impl ScopeFamily {
    /// The group of an entry key: the text before its first `/`.
    #[must_use]
    pub fn group(entry_key: &str) -> &str {
        entry_key
            .split_once('/')
            .map_or(entry_key, |(group, _)| group)
    }

    /// Whether the family keeps this entry in the head.
    #[must_use]
    pub fn is_pinned(&self, entry_key: &str) -> bool {
        self.pinned.contains(&Self::group(entry_key))
    }
}

impl PartialEq for ScopeFamily {
    fn eq(&self, other: &Self) -> bool {
        self.tag == other.tag
    }
}

impl Eq for ScopeFamily {}

impl std::hash::Hash for ScopeFamily {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.tag.hash(state);
    }
}

impl PartialOrd for ScopeFamily {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ScopeFamily {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.tag.cmp(other.tag)
    }
}

/// The logical identity of a journaled scope: its family and its key. The
/// host name of its current incarnation is kept in its [`ScopeState`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScopeId {
    pub family: ScopeFamily,
    pub key: String,
}

impl ScopeId {
    #[must_use]
    pub fn new(family: ScopeFamily, key: impl Into<String>) -> Self {
        Self {
            family,
            key: key.into(),
        }
    }
}

impl std::fmt::Display for ScopeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.family.tag, self.key)
    }
}

/// A poisoned scope ([`SpiRealm::poisoned_scopes`]): it refuses every call
/// until it is recovered or the realm is reopened.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PoisonedScope {
    /// The scope.
    pub id: ScopeId,
    /// Why it was poisoned: the failure of the batch that touched it, or
    /// the rule a call broke.
    pub cause: String,
}

/// A quarantined scope ([`SpiRealm::quarantined_scopes`]): the store
/// reports a conflict for it (two batches hold one of its versions), and it
/// refuses every call until it is repaired in the store and the realm is
/// reopened. A reopen alone quarantines it again.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct QuarantinedScope {
    /// The scope as its refusals name it: `<tag>:<key>`. A scope whose key
    /// its store name hashes (a key over 200 bytes, or with a control
    /// character) is named `<tag>:h<hash>` until a call names its key, and
    /// a chunk by its full store name.
    pub scope: String,
    /// The store names of its conflicted incarnations.
    pub names: Vec<String>,
    /// The cause its refusals carry: each conflicted incarnation with the
    /// version that holds two batches and their commit ids, and the repair.
    pub cause: String,
}

/// A scope's classification as its cell caches it: the writer fence
/// machine's entry for the scope, with the cause its refusals carry.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Classification {
    /// Neither poisoned nor quarantined.
    Usable,
    /// Poisoned: memory may differ from the host for it.
    Poisoned(String),
    /// Quarantined: the store reports a conflict for it.
    Quarantined(String),
}

/// One scope's lock and journal state.
pub type ScopeCell = Mutex<ScopeState>;

/// A locked scope.
pub type ScopeGuard = OwnedMutexGuard<ScopeState>;

#[derive(Debug, Clone)]
enum Pinned {
    Inline(Arc<Vec<u8>>),
    Chunk(ChunkRef),
}

/// What the journal keeps of one committed row entry.
#[derive(Debug, Clone)]
struct Stamp {
    digest: [u8; 32],
    len: u64,
    /// The chunk holding the value, when it is not inline.
    chunk: Option<ChunkRef>,
    /// The committed allocation of a large value (see [`SHARED_STAMP_MIN`]).
    shared: Option<Arc<Vec<u8>>>,
    /// The bytes the entry takes in a row.
    op_bytes: u64,
}

impl Stamp {
    fn matches(&self, value: &Arc<Vec<u8>>) -> bool {
        if let Some(shared) = &self.shared
            && Arc::ptr_eq(shared, value)
        {
            return true;
        }
        self.len == value.len() as u64 && self.digest == codec::sha256(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Body {
    /// Only the head is known (a listed scope not opened yet).
    Unloaded,
    /// The rows are folded into `rows` (or the scope does not exist yet).
    Loaded,
}

/// One scope's journal state: what the host holds for it, as far as this
/// process committed or loaded it.
#[derive(Debug)]
pub struct ScopeState {
    id: ScopeId,
    name: Option<ScopeName>,
    version: Option<ScopeVersion>,
    pinned: BTreeMap<String, Pinned>,
    rows: BTreeMap<String, Stamp>,
    window: WindowV1,
    live_bytes: u64,
    since_checkpoint: u64,
    /// Chunks referenced from rows of the window (spills), by row index.
    row_chunks: Vec<(u64, ChunkRef)>,
    body: Body,
    /// The adapter asked for the scope's next commit that carries its full
    /// image to be a checkpoint ([`Self::checkpoint_at_next_commit`]).
    checkpoint_asked: bool,
    /// The scope's classification, cached from the writer fence.
    classification: Classification,
}

impl ScopeState {
    fn empty(id: ScopeId) -> Self {
        Self {
            id,
            name: None,
            version: None,
            pinned: BTreeMap::new(),
            rows: BTreeMap::new(),
            window: WindowV1::default(),
            live_bytes: 0,
            since_checkpoint: 0,
            row_chunks: Vec::new(),
            body: Body::Loaded,
            checkpoint_asked: false,
            classification: Classification::Usable,
        }
    }

    fn from_head(
        id: ScopeId,
        name: ScopeName,
        version: ScopeVersion,
        head: &ScopeHeadV1,
    ) -> Result<Self, SpiError> {
        let mut pinned = BTreeMap::new();
        for (key, value) in &head.pin {
            let entry = match value {
                PinnedV1::Utf8(text) => Pinned::Inline(Arc::new(text.as_bytes().to_vec())),
                PinnedV1::Hex(text) => Pinned::Inline(Arc::new(codec::unhex(text)?)),
                PinnedV1::Chunk(chunk) => Pinned::Chunk(ChunkRef::from_wire(chunk)?),
            };
            pinned.insert(key.clone(), entry);
        }
        Ok(Self {
            id,
            name: Some(name),
            version: Some(version),
            pinned,
            rows: BTreeMap::new(),
            window: head.w,
            live_bytes: head.lb,
            since_checkpoint: head.sb,
            row_chunks: Vec::new(),
            body: if head.w.s == head.w.e {
                Body::Loaded
            } else {
                Body::Unloaded
            },
            checkpoint_asked: false,
            classification: Classification::Usable,
        })
    }

    #[must_use]
    pub fn id(&self) -> &ScopeId {
        &self.id
    }

    /// Whether the host holds an incarnation of this scope.
    #[must_use]
    pub fn exists(&self) -> bool {
        self.name.is_some()
    }

    /// Whether the rows are folded (or there are none).
    #[must_use]
    pub fn is_loaded(&self) -> bool {
        self.body == Body::Loaded
    }

    /// The poison cause, when this scope is poisoned.
    #[must_use]
    pub fn poison(&self) -> Option<&str> {
        match &self.classification {
            Classification::Poisoned(cause) => Some(cause),
            Classification::Usable | Classification::Quarantined(_) => None,
        }
    }

    /// The quarantine's cause, when the store reports a conflict for this
    /// scope.
    #[must_use]
    pub fn quarantine(&self) -> Option<&str> {
        match &self.classification {
            Classification::Quarantined(cause) => Some(cause),
            Classification::Usable | Classification::Poisoned(_) => None,
        }
    }

    /// The cause of this scope's refusal, when it refuses every call:
    /// poisoned, until it is recovered or the realm is reopened, or
    /// quarantined.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        match &self.classification {
            Classification::Poisoned(cause) | Classification::Quarantined(cause) => Some(cause),
            Classification::Usable => None,
        }
    }

    /// Whether the next commit should carry the scope's full image, so the
    /// journal writes a checkpoint: rows since the last checkpoint pass
    /// `max(4 x live bytes, 256 KiB)` ([`CHECKPOINT_FACTOR`],
    /// [`CHECKPOINT_MIN_BYTES`]), or the adapter asked for one
    /// (`checkpoint_at_next_commit`).
    #[must_use]
    pub fn wants_full_image(&self) -> bool {
        self.checkpoint_asked
            || self.since_checkpoint
                > (CHECKPOINT_FACTOR.saturating_mul(self.live_bytes)).max(CHECKPOINT_MIN_BYTES)
    }

    /// Ask for a checkpoint whatever the scope's rows amount to: the next
    /// commit that carries the scope's full image starts its rows over with
    /// that image and drops every earlier row in the same batch. For a
    /// commit that must leave nothing of the earlier rows on the host.
    pub(crate) fn checkpoint_at_next_commit(&mut self) {
        self.checkpoint_asked = true;
    }

    /// The committed entry keys under `group` (the entry `group` itself and
    /// every `group/...`), pinned and row entries alike.
    #[must_use]
    pub fn entry_keys_in_group(&self, group: &str) -> Vec<String> {
        let prefix = format!("{group}/");
        self.pinned
            .keys()
            .chain(self.rows.keys())
            .filter(|key| key.as_str() == group || key.starts_with(&prefix))
            .cloned()
            .collect()
    }

    /// The adapter installed the body [`SpiRealm::load_body`] answered: the
    /// scope may now commit.
    pub fn mark_loaded(&mut self) {
        self.body = Body::Loaded;
    }

    /// Forget the folded rows (the body is dropped from memory). The next
    /// commit needs a [`SpiRealm::load_body`] first.
    pub fn unload(&mut self) {
        if self.window.s != self.window.e {
            self.rows.clear();
            self.row_chunks.clear();
            self.body = Body::Unloaded;
        }
    }

    fn chunk_refs(&self) -> Vec<ChunkRef> {
        let mut refs: Vec<ChunkRef> = self
            .pinned
            .values()
            .filter_map(|pinned| match pinned {
                Pinned::Chunk(chunk) => Some(chunk.clone()),
                Pinned::Inline(_) => None,
            })
            .collect();
        refs.extend(self.rows.values().filter_map(|stamp| stamp.chunk.clone()));
        refs.extend(self.row_chunks.iter().map(|(_, chunk)| chunk.clone()));
        refs
    }

    fn head(
        &self,
        pinned: &BTreeMap<String, Pinned>,
        window: WindowV1,
        live: u64,
        since: u64,
    ) -> Result<Vec<u8>, SpiError> {
        let pin = pinned
            .iter()
            .map(|(key, value)| {
                let wire = match value {
                    Pinned::Inline(bytes) => codec::pin_inline(bytes),
                    Pinned::Chunk(chunk) => PinnedV1::Chunk(chunk.to_wire()),
                };
                (key.clone(), wire)
            })
            .collect();
        ScopeHeadV1 {
            f: FORMAT_V1,
            fam: self.id.family.tag.to_string(),
            key: self.id.key.clone(),
            pin,
            w: window,
            lb: live,
            sb: since,
        }
        .encode()
    }
}

/// What one call changes in one locked scope.
#[derive(Debug, Clone)]
pub enum ScopeDelta {
    /// These entries are set (`Some`) or removed (`None`); the rest stay.
    Changes(Vec<(String, Option<Arc<Vec<u8>>>)>),
    /// The scope's complete image: every entry not in it is removed. Lets
    /// the journal write a checkpoint ([`ScopeState::wants_full_image`]).
    Full(BTreeMap<String, Arc<Vec<u8>>>),
}

impl ScopeDelta {
    /// Whether the delta names no entry at all (a full image never counts
    /// as empty: it may remove every entry).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Changes(changes) if changes.is_empty())
    }
}

/// A listed head not yet claimed by an adapter.
#[derive(Debug, Clone)]
struct ListedHead {
    name: ScopeName,
    version: ScopeVersion,
    head: ScopeHeadV1,
}

/// One kind's listing as the open keeps it: every visible scope's head, and
/// every conflicted scope.
#[derive(Debug, Default)]
struct KindHeads {
    heads: Vec<ScopeHead>,
    conflicts: Vec<ScopeConflict>,
}

/// The possible changes to one scope that this writer sent to the host
/// without an acknowledgement. Its last known head is also possible.
/// A deletion leaves no head to carry its commit id.
#[derive(Debug, Default)]
struct Unsettled {
    /// A deletion has no resulting version, but it belongs to a particular
    /// atomic batch just as a write does.
    updates: Vec<(CommitId, Option<ScopeVersion>)>,
}

/// One kind's listing as a re-acquire keeps it. Only a scope with an
/// outstanding batch needs the commit id from its head.
#[derive(Debug, Default)]
struct KindVersions {
    versions: Vec<(String, ScopeVersion)>,
    commit_ids: Vec<(String, CommitId)>,
    conflicts: Vec<ScopeConflict>,
}

/// A re-acquire's listing of every kind.
#[derive(Debug, Default)]
struct Listing {
    /// Every visible scope's version.
    heads: HashMap<(ScopeKind, String), ScopeVersion>,
    /// The listed commit ids of scopes with an outstanding batch.
    commit_ids: HashMap<(ScopeKind, String), CommitId>,
    /// Every conflicted scope.
    conflicts: Vec<ScopeConflict>,
}

/// Whether a re-acquire's listing shows exactly the conflicts the writer
/// fence recorded, `versions` and `commit_ids` by name: each listed conflict
/// matches the record of its own name, at the same version and, where both
/// name commit ids, with the same ids (ids known on one side only do not
/// make it foreign), and each recorded name is listed as a conflict, not
/// among the heads. Anything else is a change this writer did not make: a
/// conflict on a scope not quarantined, a recorded one at another version
/// or with other ids, one listed among the heads (repaired meanwhile, or a
/// cut that now hides one of its batches), or one missing from both lists.
/// An owner quarantined at a load for its chunk's conflict records the
/// chunk's name, never its own, so its unchanged head is no change.
fn listed_conflicts_match(
    listed: &Listing,
    versions: &BTreeMap<String, u64>,
    commit_ids: &BTreeMap<String, BTreeSet<String>>,
) -> bool {
    let conflicted: HashSet<&str> = listed
        .conflicts
        .iter()
        .map(|conflict| conflict.name.as_str())
        .collect();
    let visible: HashSet<&str> = listed.heads.keys().map(|(_, name)| name.as_str()).collect();
    let each_listed_is_recorded = listed.conflicts.iter().all(|conflict| {
        let name = conflict.name.as_str();
        let same_ids = match commit_ids.get(name) {
            Some(recorded) if !recorded.is_empty() && !conflict.commit_ids.is_empty() => {
                let listed: BTreeSet<String> = conflict
                    .commit_ids
                    .iter()
                    .map(|id| id.as_str().to_string())
                    .collect();
                &listed == recorded
            }
            _ => true,
        };
        versions.get(name) == Some(&conflict.version.get()) && same_ids
    });
    let each_recorded_is_listed = versions
        .keys()
        .all(|name| conflicted.contains(name.as_str()) && !visible.contains(name.as_str()));
    each_listed_is_recorded && each_recorded_is_listed
}

#[derive(Debug, Clone)]
struct ChunkMeta {
    version: ScopeVersion,
    owner: String,
}

/// A chunk to write before the batch that references it.
#[derive(Debug, Clone)]
struct PendingChunk {
    chunk: ChunkRef,
    owner: ScopeName,
    bytes: Arc<Vec<u8>>,
}

/// The planned update of one scope.
struct ScopePlan {
    index: usize,
    family_tag: &'static str,
    key: String,
    old_window: WindowV1,
    old_since: u64,
    scope: ScopeRef,
    previous: Option<ScopeVersion>,
    next: ScopeVersion,
    delete: bool,
    pinned_after: BTreeMap<String, Pinned>,
    rows: Vec<Row>,
    checkpoint: bool,
    row_changes: Vec<(String, Option<Stamp>)>,
    live_after: u64,
    new_chunks: Vec<PendingChunk>,
    dead_chunks: Vec<ChunkRef>,
    spill: Option<ChunkRef>,
}

impl ScopePlan {
    fn row_bytes(&self) -> usize {
        self.rows.iter().map(Row::len).sum()
    }
}

/// The realm's writer fence: the state of its `HostStoreWriterFenceMachine`
/// (the writer's phase, the token it commits with, the grant it has not
/// installed, the acquires it gave up on and the holder it waits out, and
/// which scopes are poisoned or quarantined), and what the machine leaves to
/// the realm: the texts of the realm's loss and of each poisoned scope, the
/// names each quarantined key was recorded with, and the instant the
/// waited-out holder's recorded lease ends.
struct WriterFence {
    machine: HostStoreWriterFenceMachineAuthority,
    /// Why the realm was lost, in words, recorded with the machine's loss.
    lost: Option<String>,
    /// The waited-out holder and the instant its recorded lease ends unless
    /// it is renewed: when the answer arrived plus what the store said
    /// remained of it, capped at the declared lease. For an exact answer
    /// that is the store's own end; a store that rounds the remaining lease
    /// down makes it early, and the holder met again after it, its lease not
    /// moved later by more than one renew interval, is waited out again.
    waited_until: Option<(FenceToken, Instant)>,
    /// Each poisoned scope, with its cause in words, by the key the machine
    /// records it under: written only with the machine's
    /// `ScopePoisonRecorded`.
    poisoned: BTreeMap<String, PoisonedScope>,
    /// The conflicted incarnations each quarantined key was recorded with,
    /// by name: written only with the machine's `ScopeQuarantineRecorded`.
    quarantined: BTreeMap<String, BTreeSet<String>>,
}

impl WriterFence {
    /// The writer fence of a realm the open granted `token`.
    fn opened(token: FenceToken) -> Self {
        let mut fence = Self {
            machine: HostStoreWriterFenceMachineAuthority::new(),
            lost: None,
            waited_until: None,
            poisoned: BTreeMap::new(),
            quarantined: BTreeMap::new(),
        };
        fence.apply(FenceInput::Open { token: token.get() }, |_| String::new());
        fence
    }

    fn phase(&self) -> FencePhase {
        self.machine.state().lifecycle_phase
    }

    /// The classification of the scope the machine records under `key`,
    /// with its refusal's cause; `live` is the incarnation the open listed
    /// beside a conflicted one, which the quarantine's cause names too.
    fn classification(&self, key: &str, live: Option<&ScopeName>) -> Classification {
        if self.machine.state().quarantined_keys.contains(key) {
            Classification::Quarantined(self.quarantine_cause(key, live))
        } else if let Some(poisoned) = self.poisoned.get(key) {
            Classification::Poisoned(poisoned.cause.clone())
        } else {
            Classification::Usable
        }
    }

    /// The cause a quarantined key's refusals carry: each conflicted
    /// incarnation recorded for it, with its version and commit ids, the
    /// live incarnation beside them, and the repair.
    fn quarantine_cause(&self, key: &str, live: Option<&ScopeName>) -> String {
        let state = self.machine.state();
        let mut parts: Vec<String> = self
            .quarantined
            .get(key)
            .into_iter()
            .flatten()
            .map(|name| {
                let version = state
                    .quarantine_versions
                    .get(name)
                    .copied()
                    .unwrap_or_default();
                let ids = match state.quarantine_commit_ids.get(name) {
                    Some(ids) if !ids.is_empty() => format!(
                        "commit ids {}",
                        ids.iter().cloned().collect::<Vec<_>>().join(", ")
                    ),
                    _ => "the store names no commit ids".to_string(),
                };
                format!("{name} is conflicted in the store at version {version} ({ids})")
            })
            .collect();
        if let Some(live) = live {
            parts.push(format!("its live incarnation is {live}"));
        }
        format!(
            "{}: repair the scope in the store, then reopen the realm",
            parts.join("; ")
        )
    }

    /// Apply `input` to the machine. When the input loses the realm, `loss`
    /// describes the loss from the machine's cause; the description is kept
    /// with the machine's state and logged.
    fn apply(
        &mut self,
        input: FenceInput,
        loss: impl FnOnce(WriterFenceLostCause) -> String,
    ) -> Vec<FenceEffect> {
        let effects = match HostStoreWriterFenceMachineMutator::apply(&mut self.machine, input) {
            Ok(transition) => transition.effects().to_vec(),
            Err(error) => {
                // Every (phase, input) pair has an arm; a refusal from the
                // kernel is a broken rule of the machine, and changes
                // nothing.
                tracing::error!(?error, "host store writer fence refused an input");
                return Vec::new();
            }
        };
        let mut loss = Some(loss);
        for effect in &effects {
            if let FenceEffect::RealmLost { cause } = effect
                && let Some(loss) = loss.take()
            {
                let text = loss(*cause);
                tracing::error!(
                    cause = %text,
                    "host store realm poisoned; every call refuses until it is reopened"
                );
                self.lost = Some(text);
            }
        }
        effects
    }
}

/// The shared realm handle. See the module documentation.
pub struct SpiRealm {
    host: Arc<dyn HostStore>,
    config: SpiRealmConfig,
    timing: FenceTiming,
    /// How long after the start of the last successful acquire or renew
    /// this writer may write (the lease minus the self-fence margin).
    self_fence_window: Duration,
    /// The writer fence: its machine decides when the writer stops,
    /// re-acquires, resumes or loses the realm, and the token it commits
    /// with.
    writer_fence: StdMutex<WriterFence>,
    /// What the open waited out of a superseded holder's lease.
    superseded_lease: Duration,
    writer: String,
    counter: AtomicU64,
    /// The start of the last successful acquire or renew: the self-fence
    /// window counts from it.
    lease_start: StdMutex<Instant>,
    /// Commits hold it shared; a re-acquire holds it exclusive, so no batch
    /// carrying the old token is in flight when the token changes.
    fence_gate: tokio::sync::RwLock<()>,
    /// How many commits settle slowly now ([`Self::slow_settles`]).
    slow_settles: tokio::sync::watch::Sender<usize>,
    /// Tells the commits that wait for a stopped writer that a re-acquire
    /// resumed it ([`Self::lease_before_first_batch`]).
    resumed: tokio::sync::Notify,
    /// Serializes re-acquires.
    renew_gate: Mutex<()>,
    /// The re-acquire [`Self::ensure_lease`] runs on a task of its own, while
    /// one is in flight: every caller of a stopped writer waits on that one
    /// attempt, so waits that give up during an outage leave one attempt
    /// behind them, not one each.
    reacquire_in_flight: StdMutex<Option<SharedReacquire>>,
    /// The version of every visible scope as this writer last saw or wrote
    /// it: a re-acquire compares a fresh listing with it to prove no other
    /// writer committed while this one was stopped. `None` until the open's
    /// listing installs it: a re-acquire compares only with a baseline the
    /// open installed, and without one it neither acquires nor lists.
    known_heads: StdMutex<Option<HashMap<(ScopeKind, String), ScopeVersion>>>,
    /// Scopes touched by a batch that was handed to the host and is not
    /// acknowledged (its settle is running, ended with the outcome unknown,
    /// or was dropped with its call). A landed batch on the scope settles it.
    uncertain: StdMutex<HashMap<(ScopeKind, String), Unsettled>>,
    cells: StdMutex<HashMap<ScopeId, Arc<ScopeCell>>>,
    /// The writer generation of each scope that was recovered
    /// ([`Self::recover_scope`]): how often the writer fence recovered it. A
    /// scope without an entry is at zero. A cache of the fence's own count,
    /// written only with its `ScopeRecovered`, under the scope's lock and
    /// with the writer fence's lock held (this lock is taken after it and
    /// never before), and kept in memory only.
    generations: StdMutex<HashMap<ScopeId, u64>>,
    /// Test support: the advances made on top of the fence's count
    /// ([`Self::advance_generation`]).
    #[cfg(any(test, feature = "test-support"))]
    generation_advances: StdMutex<HashMap<ScopeId, u64>>,
    #[cfg(test)]
    advance_at_next_view: StdMutex<Option<ScopeId>>,
    /// What an adapter published of a scope's committed state for a reader
    /// that does not take the scope ([`Self::publish_committed_view`]), by
    /// scope. An entry is taken out wherever the scope's committed state
    /// changes or stops being known: at every adopted batch, at every
    /// poison, at a quarantine, and when the adapter drops the scope's body
    /// from memory. The loss of the realm takes every entry out.
    committed_views: StdMutex<HashMap<ScopeId, Arc<dyn Any + Send + Sync>>>,
    /// Told whenever a view is published, and whenever a scope, or the
    /// realm, starts to refuse its calls
    /// ([`Self::committed_view_published`]): a read that waits for a scope
    /// listens, and looks at the scope's view and at its refusal again.
    view_published: tokio::sync::Notify,
    /// Which calls wait for a scope's cell or for an adapter's gate, and how
    /// those locks are let go ([`super::handoff`]).
    handoff: HandoffRecord,
    listed: StdMutex<HashMap<String, Vec<ListedHead>>>,
    /// Families claimed so far, with the refusal of a claim that failed.
    claimed: StdMutex<HashMap<&'static str, Result<(), String>>>,
    chunks: StdMutex<HashMap<String, ChunkMeta>>,
    /// Per-realm adapter state, one value per type ([`SpiRealm::extension`]).
    extensions: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
    /// The renew timeout in force: the configured one, held to the renew
    /// interval.
    renew_timeout: Duration,
    /// This realm, for the work it hands to tasks of its own.
    me: std::sync::Weak<SpiRealm>,
}

impl std::fmt::Debug for SpiRealm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpiRealm")
            .field("fence", &self.fence())
            .field("writer", &self.writer)
            .field("poisoned", &self.realm_poisoned())
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl SelfFence for SpiRealm {
    fn window(&self) -> SelfFenceWindow {
        SelfFenceWindow {
            elapsed: self.lease_started().elapsed(),
            window: self.self_fence_window,
            renew_failed: lock(&self.writer_fence).machine.state().writer_stopped,
        }
    }

    /// While the window is open, the reading as it is: a clock read, no
    /// store I/O. Otherwise the dispatch waits for the re-acquire a write
    /// would wait for ([`SpiRealm::ensure_lease`]: it joins the re-acquire in
    /// flight, or starts one on a task of its own when none is, so the realm
    /// runs one at a time and giving up on it leaves that one running), for
    /// at most [`SpiRealm::dispatch_wait_bound`], and reads the window again:
    /// open only when a re-acquire resumed the writer. A
    /// re-acquire that fails without proving another writer (the store
    /// refused an acquire, or the renew after it failed) is tried again
    /// after one renew interval, as the realm's own renewal does, until the
    /// bound; another writer (the realm is poisoned) ends the wait at once.
    async fn dispatch_window(&self) -> SelfFenceWindow {
        let window = SelfFence::window(self);
        if window.is_open() {
            return window;
        }
        let bound = self.dispatch_wait_bound();
        let retry_after = self.timing.renew_interval();
        let mut last_error = None;
        let reacquired = tokio::time::timeout(bound, async {
            loop {
                match self.ensure_lease().await {
                    Ok(()) => return,
                    Err(error @ SpiError::RealmPoisoned(_)) => {
                        last_error = Some(error);
                        return;
                    }
                    Err(error) => last_error = Some(error),
                }
                tokio::time::sleep(retry_after).await;
            }
        })
        .await;
        // The window read after the wait decides, not the attempts' outcome:
        // another attempt may have resumed the writer meanwhile, or a new
        // stop may have closed the window again since.
        let window = SelfFence::window(self);
        if !window.is_open() {
            match (reacquired, last_error) {
                (_, Some(error @ SpiError::RealmPoisoned(_))) => tracing::warn!(
                    %error,
                    "host store writer's fence window is closed and the realm is lost; the \
                     dispatch does not proceed"
                ),
                (Ok(()), _) => tracing::warn!(
                    "host store writer's fence window closed again right after its re-acquire; \
                     the dispatch does not proceed"
                ),
                (Err(_), Some(error)) => tracing::warn!(
                    %error,
                    ?bound,
                    "host store writer's fence window stayed closed: no re-acquire restored it \
                     within the dispatch wait bound; the dispatch does not proceed"
                ),
                (Err(_), None) => tracing::warn!(
                    ?bound,
                    "host store writer's fence window stayed closed: its re-acquire did not \
                     finish within the dispatch wait bound; the dispatch does not proceed"
                ),
            }
        }
        window
    }

    /// The realm lost its fence: it is poisoned (another writer's holder or
    /// batch, a fenced-out renew or commit, a store that broke its token
    /// order, or a break of the writer's own rules), and this writer never
    /// resumes.
    fn lost(&self) -> bool {
        lock(&self.writer_fence).phase() == FencePhase::Lost
    }
}

/// How long a dispatch waits, at most, for the re-acquire of a writer whose
/// fence window closed ([`SelfFence::dispatch_window`]): the re-acquire's
/// own bounded steps, its two acquires (the exclusive one, then the takeover
/// of the writer's own lease, each under `acquire_timeout`) and its renew
/// (under `renew_timeout`), plus one self-fence window for its steps that
/// have no timeout of their own (the drain of the commits in flight and the
/// listing of every head).
///
/// The bound keeps the run loop from waiting on a store that does not
/// answer; fence safety does not depend on it, since a dispatch proceeds
/// only on an open window. Right after a renew stop the store still records
/// this writer's lease, so a re-acquire takes both acquires; under the tail
/// latency that stopped the writer they are slow too, and a bound of one
/// self-fence window alone cuts such a re-acquire off.
pub(crate) fn dispatch_wait_bound(
    self_fence_window: Duration,
    acquire_timeout: Duration,
    renew_timeout: Duration,
) -> Duration {
    self_fence_window
        .saturating_add(acquire_timeout.saturating_mul(2))
        .saturating_add(renew_timeout)
}

/// The pause before a commit's next attempt, after `attempt` failed ones (1
/// after the first): the doubling schedule (100 ms, doubling up to 3.2 s)
/// lengthened by up to half of itself, never past 3.2 s. The share comes
/// from the batch's commit id and the attempt number, so batches that fail
/// together do not retry together, and one batch pauses the same on every
/// run. No pause is shorter than the schedule's, so a batch makes no more
/// attempts within its retry budget than the schedule allows.
pub(crate) fn commit_retry_pause(commit_id: &CommitId, attempt: u32) -> Duration {
    let schedule = 50_u64.saturating_mul(1 << attempt.min(6));
    let longest = 50_u64 << 6;
    let mut seed = commit_id.as_str().as_bytes().to_vec();
    seed.extend_from_slice(&attempt.to_be_bytes());
    let draw = codec::sha256(&seed)
        .iter()
        .take(8)
        .fold(0_u64, |draw, byte| (draw << 8) | u64::from(*byte));
    let share = draw % (schedule / 2 + 1);
    Duration::from_millis(schedule.saturating_add(share).min(longest))
}

/// One commit counted in [`SpiRealm::slow_settles`] for as long as it lives.
/// It is a local of the future that counts it, a settle or a commit's wait
/// for a stopped writer, so the count falls on every way that future ends:
/// landed, refused (the caller poisons), fenced out, past its retry budget,
/// or dropped part way (a cancelled call).
struct SlowSettle<'a>(&'a tokio::sync::watch::Sender<usize>);

impl<'a> SlowSettle<'a> {
    fn count(slow_settles: &'a tokio::sync::watch::Sender<usize>) -> Self {
        slow_settles.send_modify(|count| *count = count.saturating_add(1));
        Self(slow_settles)
    }
}

impl Drop for SlowSettle<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count = count.saturating_sub(1));
    }
}

/// The re-acquire in flight, shared by every caller that waits on it.
type SharedReacquire =
    futures::future::Shared<futures::future::BoxFuture<'static, Result<(), SpiError>>>;

/// A body read and folded: its values, its stamps, and the chunks its rows
/// spill to, by row index.
type FoldedBody = (
    BTreeMap<String, Arc<Vec<u8>>>,
    BTreeMap<String, Stamp>,
    Vec<(u64, ChunkRef)>,
);

/// The rows of an unloaded scope, folded and not installed
/// ([`SpiRealm::fold_rows_of`]): which row entries the scope holds, known
/// before the chunk of any entry is read. [`SpiRealm::load_folded`] turns it
/// into the scope's body.
pub(crate) struct FoldedRows {
    folded: FoldedBody,
}

impl FoldedRows {
    /// The keys of the row entries the scope holds.
    pub(crate) fn entry_keys(&self) -> impl Iterator<Item = &str> {
        self.folded.1.keys().map(String::as_str)
    }
}

/// Clears the realm's re-acquire slot when the re-acquire task ends, however
/// it ends.
struct ClearReacquireInFlight(Arc<SpiRealm>);

impl Drop for ClearReacquireInFlight {
    fn drop(&mut self) {
        *lock(&self.0.reacquire_in_flight) = None;
    }
}

/// What a re-acquire does after an acquire answered, as its writer fence
/// decided.
enum AcquireNext {
    /// Take the writer's own recorded lease over.
    Takeover,
    /// Prove the grant with a fresh listing.
    Prove(FenceGrant),
}

/// Log that the writer stopped, and why.
fn writer_stopped(cause: &str) {
    tracing::warn!(%cause, "host store writer stopped; it resumes only on a fresh acquire");
}

/// The refusal of a re-acquire with no baseline to compare its listing
/// with: the open failed before its listing installed one.
fn no_baseline() -> SpiError {
    SpiError::LeaseLapsed(
        "the realm's open did not install its listing, which a re-acquire compares with".into(),
    )
}

/// What a realm loss reported as `text` answers when the writer fence
/// refused the report before the realm opened: a misuse that names the
/// refusal. `None` otherwise: the loss's recorded cause answers, whether the
/// report lost the realm or the realm was lost already.
pub(crate) fn refused_loss(effects: &[FenceEffect], text: &str) -> Option<SpiError> {
    effects.iter().find_map(|effect| match effect {
        FenceEffect::RequestRefused {
            reason: WriterFenceRefusal::NotOpened,
        } => Some(SpiError::Misuse(format!(
            "a realm loss was reported before the realm opened, and refused: {text}"
        ))),
        _ => None,
    })
}

fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The family tag a classification key starts with.
fn key_tag(key: &str) -> &str {
    key.split_once(':').map_or(key, |(tag, _)| tag)
}

fn next_version(previous: Option<ScopeVersion>) -> Result<ScopeVersion, SpiError> {
    match previous {
        None => Ok(ScopeVersion::FIRST),
        Some(previous) => previous
            .next()
            .ok_or_else(|| SpiError::Corrupt("a scope version overflowed".into())),
    }
}

fn op_bytes(key: &str, value_len: usize) -> u64 {
    (1 + 4 + key.len() + 4 + value_len) as u64
}

impl SpiRealm {
    /// Acquire the realm's fence, start renewing it, wait out a superseded
    /// holder's lease, and list every head (after the acquire, before
    /// the first commit). Chunks whose owner no longer exists are deleted.
    /// A scope the listing reports conflicted is quarantined, and the rest
    /// of the realm opens.
    ///
    /// That listing installs the baseline a re-acquire compares with. The
    /// open holds the gate a re-acquire takes from before the renewal starts
    /// until the baseline is in place: a renew that fails meanwhile stops the
    /// writer, and its re-acquire waits for the open's listing instead of
    /// listing beside it and comparing with no baseline. Renews do not take
    /// the gate, so they keep the lease through the listing.
    ///
    /// # Errors
    /// [`SpiError::Held`] when an exclusive acquire meets a live holder; the
    /// host retries after `remaining`, or takes over.
    pub async fn open(
        host: Arc<dyn HostStore>,
        config: SpiRealmConfig,
    ) -> Result<Arc<Self>, SpiError> {
        let timing = host.fence_timing();
        let self_fence_window = timing.self_fence_window();
        let started = Instant::now();
        let grant = match host.acquire_fence(config.acquire).await {
            Ok(grant) => grant,
            Err(HostStoreError::Held { holder, remaining }) => {
                return Err(SpiError::Held { holder, remaining });
            }
            Err(error) => return Err(SpiError::Host(error)),
        };
        let renew_timeout = config.renew_timeout.min(timing.renew_interval());
        let realm = Arc::new_cyclic(|me| Self {
            host,
            timing,
            self_fence_window,
            writer_fence: StdMutex::new(WriterFence::opened(grant.token)),
            superseded_lease: grant.superseded_lease,
            writer: uuid::Uuid::now_v7().simple().to_string(),
            counter: AtomicU64::new(0),
            lease_start: StdMutex::new(started),
            fence_gate: tokio::sync::RwLock::new(()),
            slow_settles: tokio::sync::watch::Sender::new(0),
            resumed: tokio::sync::Notify::new(),
            renew_gate: Mutex::new(()),
            reacquire_in_flight: StdMutex::new(None),
            known_heads: StdMutex::new(None),
            uncertain: StdMutex::new(HashMap::new()),
            cells: StdMutex::new(HashMap::new()),
            generations: StdMutex::new(HashMap::new()),
            #[cfg(any(test, feature = "test-support"))]
            generation_advances: StdMutex::new(HashMap::new()),
            #[cfg(test)]
            advance_at_next_view: StdMutex::new(None),
            committed_views: StdMutex::new(HashMap::new()),
            view_published: tokio::sync::Notify::new(),
            handoff: HandoffRecord::default(),
            listed: StdMutex::new(HashMap::new()),
            claimed: StdMutex::new(HashMap::new()),
            chunks: StdMutex::new(HashMap::new()),
            extensions: Mutex::new(HashMap::new()),
            config,
            renew_timeout,
            me: me.clone(),
        });
        // No re-acquire lists until this open's listing installed the
        // baseline it compares with.
        let listing = realm.fence_gate.write().await;
        realm.spawn_renewal();
        if !grant.superseded_lease.is_zero() {
            // The superseded holder stops writing the self-fence margin
            // before its recorded lease ends; nothing here serves until that
            // lease is over.
            tokio::time::sleep(grant.superseded_lease).await;
        }
        if let Err(error) = realm.list_all().await {
            // The realm is never served. The writer fence hears so before
            // the gate drops, and refuses any re-acquire: there is no
            // baseline to compare a fresh listing with.
            realm.apply_fence(FenceInput::OpenListingFailed, |_| String::new());
            return Err(error);
        }
        drop(listing);
        realm.sweep_ownerless_chunks().await;
        Ok(realm)
    }

    /// The fence token this realm commits with now.
    #[must_use]
    pub fn fence(&self) -> FenceToken {
        FenceToken::new(lock(&self.writer_fence).machine.state().token)
    }

    /// The options this realm was opened with.
    #[must_use]
    pub fn config(&self) -> &SpiRealmConfig {
        &self.config
    }

    /// The host's fence timing.
    #[must_use]
    pub fn timing(&self) -> FenceTiming {
        self.timing
    }

    /// How the host asked for session documents to be kept
    /// ([`HostStore::session_document_layout`]).
    #[must_use]
    pub fn session_document_layout(&self) -> SessionDocumentLayout {
        self.host.session_document_layout()
    }

    /// How long a dispatch waits, at most, for this writer's re-acquire once
    /// its fence window closed: the re-acquire's own bounded steps, its two
    /// acquires (the exclusive one, then the takeover of this writer's own
    /// lease, each under [`SpiRealmConfig::renew_timeout`]) and its renew
    /// (held to one renew interval), plus one self-fence window for its
    /// steps that have no timeout of their own (the drain of the commits in
    /// flight and the listing of every head). 35 s at the default timing and
    /// configuration.
    #[must_use]
    pub fn dispatch_wait_bound(&self) -> Duration {
        dispatch_wait_bound(
            self.self_fence_window,
            self.config.renew_timeout,
            self.renew_timeout,
        )
    }

    /// What remained of the superseded holder's recorded lease, which the
    /// open waited out before it served anything; zero when the acquire
    /// superseded no live holder.
    #[must_use]
    pub fn superseded_lease(&self) -> Duration {
        self.superseded_lease
    }

    /// The realm poison cause, when the fence was lost.
    #[must_use]
    pub fn realm_poisoned(&self) -> Option<String> {
        let fence = lock(&self.writer_fence);
        (fence.phase() == FencePhase::Lost).then(|| fence.lost.clone().unwrap_or_default())
    }

    /// Whether any scope is poisoned.
    #[must_use]
    pub fn has_poisoned_scopes(&self) -> bool {
        !lock(&self.writer_fence)
            .machine
            .state()
            .poisoned_scopes
            .is_empty()
    }

    /// Whether the scope `id` is poisoned: it refuses every call until it
    /// is recovered or the realm is reopened.
    #[must_use]
    pub fn scope_poisoned(&self, id: &ScopeId) -> bool {
        lock(&self.writer_fence)
            .machine
            .state()
            .poisoned_scopes
            .contains_key(&codec::scope_key(id.family.tag, &id.key))
    }

    /// Whether the scope `id` refuses every call: it is poisoned, until it
    /// is recovered or the realm is reopened, or quarantined.
    #[must_use]
    pub fn scope_refused(&self, id: &ScopeId) -> bool {
        let key = codec::scope_key(id.family.tag, &id.key);
        let fence = lock(&self.writer_fence);
        let state = fence.machine.state();
        state.poisoned_scopes.contains_key(&key) || state.quarantined_keys.contains(&key)
    }

    /// The refusal a call on the scope `id` answers while the scope is
    /// poisoned or quarantined, read from the writer fence's record without
    /// the scope's lock; `None` for a scope that takes calls. For a reader
    /// that finds the scope taken and must not wait for the call that has
    /// it: what the scope refuses with does not depend on that call. A
    /// poisoned scope's refusal is the one [`Self::check_scope`] answers
    /// under the lock. A quarantined scope's names every conflicted
    /// incarnation as that one does, and not the live incarnation, which
    /// only the scope's own state names.
    pub(crate) fn scope_refusal(&self, id: &ScopeId) -> Option<SpiError> {
        let key = codec::scope_key(id.family.tag, &id.key);
        let classification = lock(&self.writer_fence).classification(&key, None);
        match classification {
            Classification::Usable => None,
            Classification::Poisoned(cause) => Some(SpiError::ScopePoisoned {
                scope: id.to_string(),
                cause,
            }),
            Classification::Quarantined(cause) => Some(SpiError::ScopeQuarantined {
                scope: id.to_string(),
                cause,
            }),
        }
    }

    /// Every poisoned scope, in scope order, with its cause. A scope stays
    /// poisoned until it is recovered or the realm is reopened.
    #[must_use]
    pub fn poisoned_scopes(&self) -> Vec<PoisonedScope> {
        self.poisoned_where(|_| true)
    }

    /// The poisoned scopes of `family`, in key order, with their causes.
    #[must_use]
    pub fn poisoned_scopes_of(&self, family: ScopeFamily) -> Vec<PoisonedScope> {
        self.poisoned_where(|id| id.family == family)
    }

    /// The poisoned scopes `keep` keeps, in scope order: the writer fence's
    /// entries, with the causes recorded with them.
    fn poisoned_where(&self, keep: impl Fn(&ScopeId) -> bool) -> Vec<PoisonedScope> {
        let fence = lock(&self.writer_fence);
        let mut poisoned: Vec<PoisonedScope> = fence
            .machine
            .state()
            .poisoned_scopes
            .keys()
            .filter_map(|key| fence.poisoned.get(key))
            .filter(|scope| keep(&scope.id))
            .cloned()
            .collect();
        poisoned.sort_by(|left, right| left.id.cmp(&right.id));
        poisoned
    }

    /// Every quarantined scope, in key order: the store reports a conflict
    /// for each, and each refuses every call until it is repaired in the
    /// store and the realm is reopened.
    #[must_use]
    pub fn quarantined_scopes(&self) -> Vec<QuarantinedScope> {
        self.quarantined_where(None)
            .into_iter()
            .map(|(scope, _)| scope)
            .collect()
    }

    /// The quarantine of the scope `id`, when the store reports a conflict
    /// for it: named by `id`, with its conflicted incarnations (the same
    /// store names [`Self::quarantined_scopes`] lists, which names a scope
    /// whose store name hashes its key by that name until a call names it)
    /// and the cause its refusals carry. Reads the writer fence only, and
    /// names nothing: an adapter that knows a key matches it to a
    /// quarantine the realm lists by a hash.
    #[must_use]
    pub fn quarantine_of(&self, id: &ScopeId) -> Option<QuarantinedScope> {
        let key = codec::scope_key(id.family.tag, &id.key);
        let fence = lock(&self.writer_fence);
        if !fence.machine.state().quarantined_keys.contains(&key) {
            return None;
        }
        let names = fence
            .quarantined
            .get(&key)
            .map(|names| names.iter().cloned().collect())
            .unwrap_or_default();
        Some(QuarantinedScope {
            scope: id.to_string(),
            names,
            cause: fence.quarantine_cause(&key, None),
        })
    }

    /// The quarantined scopes of `families` (of any family with `None`), in
    /// key order, each with the id a call names it by when the realm knows
    /// it: its store name keeps its key verbatim, or a call named it.
    fn quarantined_where(
        &self,
        families: Option<&[ScopeFamily]>,
    ) -> Vec<(QuarantinedScope, Option<ScopeId>)> {
        let entries: Vec<(String, Vec<String>, String)> = {
            let fence = lock(&self.writer_fence);
            fence
                .machine
                .state()
                .quarantined_keys
                .iter()
                .filter(|key| {
                    families.is_none_or(|families| {
                        families.iter().any(|family| key_tag(key) == family.tag)
                    })
                })
                .map(|key| {
                    let names = fence
                        .quarantined
                        .get(key)
                        .map(|names| names.iter().cloned().collect())
                        .unwrap_or_default();
                    (key.clone(), names, fence.quarantine_cause(key, None))
                })
                .collect()
        };
        if entries.is_empty() {
            return Vec::new();
        }
        // The ids calls named, for the keys their store names hash. The
        // writer fence's lock is not held: the cells lock comes first.
        let named: HashMap<String, ScopeId> = lock(&self.cells)
            .keys()
            .map(|id| (codec::scope_key(id.family.tag, &id.key), id.clone()))
            .filter(|(key, _)| entries.iter().any(|(quarantined, ..)| quarantined == key))
            .collect();
        entries
            .into_iter()
            .map(|(key, names, cause)| {
                let tag = key_tag(&key);
                let id = named.get(&key).cloned().or_else(|| {
                    families
                        .into_iter()
                        .flatten()
                        .find(|family| family.tag == tag)
                        .and_then(|family| {
                            codec::plain_key(&key, family.tag)
                                .map(|plain| ScopeId::new(*family, plain))
                        })
                });
                let scope = match (&id, codec::plain_key(&key, tag)) {
                    (Some(id), _) => id.to_string(),
                    (None, Some(plain)) if tag != CHUNK_TAG => format!("{tag}:{plain}"),
                    (None, _) => key.clone(),
                };
                (
                    QuarantinedScope {
                        scope,
                        names,
                        cause,
                    },
                    id,
                )
            })
            .collect()
    }

    /// The scopes of `family` that refuse every call, poisoned until they
    /// are recovered or the realm is reopened, or quarantined until they
    /// are repaired in the store and the realm is reopened, each with its
    /// refusal: the reads
    /// that list runtimes name each one. The first list holds every such
    /// scope the realm can name by its id, in scope order; the second every
    /// quarantined scope of `family` whose store name hashes its key and
    /// that no call named yet, its refusal naming it by that name: such a
    /// read cannot name it, answers the others, and reports it there.
    pub(crate) fn refused_scopes_of(
        &self,
        family: ScopeFamily,
    ) -> (Vec<(ScopeId, RefusedScope)>, Vec<RefusedScope>) {
        let mut refused: Vec<(ScopeId, RefusedScope)> = self
            .poisoned_scopes_of(family)
            .into_iter()
            .map(|scope| {
                let refusal = RefusedScope::new(scope.id.to_string(), scope.cause);
                (scope.id, refusal)
            })
            .collect();
        let mut unnamed = Vec::new();
        for (scope, id) in self.quarantined_where(Some(&[family])) {
            match id {
                Some(id) => {
                    let refusal = RefusedScope::of_quarantined(id.to_string(), scope.cause);
                    refused.push((id, refusal));
                }
                None => unnamed.push(RefusedScope::of_quarantined(scope.scope, scope.cause)),
            }
        }
        refused.sort_by(|left, right| left.0.cmp(&right.0));
        refused.dedup_by(|left, right| left.0 == right.0);
        (refused, unnamed)
    }

    /// Refuse when the realm is poisoned.
    pub fn check_realm(&self) -> Result<(), SpiError> {
        match self.realm_poisoned() {
            Some(cause) => Err(SpiError::RealmPoisoned(cause)),
            None => Ok(()),
        }
    }

    /// Refuse a cross-scope read while the realm or any scope is poisoned
    /// or quarantined: a poisoned scope's memory may be ahead of the host,
    /// and a quarantined one is not in memory at all. The conservative
    /// form, for a read that may depend on a scope of any family; an
    /// adapter names the families a read depends on with
    /// [`Self::check_cross_scope_read_of`].
    ///
    /// # Errors
    /// [`SpiError::RealmPoisoned`], [`SpiError::ScopesQuarantined`] naming
    /// every quarantined scope and every poisoned one, or
    /// [`SpiError::ScopesPoisoned`] naming every poisoned scope when none
    /// is quarantined.
    pub fn check_cross_scope_read(&self) -> Result<(), SpiError> {
        self.check_realm()?;
        Self::refuse_scopes(self.poisoned_scopes(), self.quarantined_scopes())
    }

    /// Refuse a read across every scope of `families` while the realm, or a
    /// scope of one of those families, is poisoned or quarantined: a
    /// poisoned scope's memory may differ from the host, a quarantined
    /// scope is not in memory, and the read answers from memory.
    ///
    /// A scope of another family cannot change what such a read answers. A
    /// scope's memory changes only under its own lock, in a call that
    /// commits before releasing it, or the scope is poisoned, and a call that
    /// touches memory outside the scopes it locked poisons the scope it
    /// touched (or the realm, when that scope is busy). So a read of these
    /// families' memory never depends on another family's poisoned or
    /// quarantined scope, and is answered while one exists.
    ///
    /// # Errors
    /// [`SpiError::RealmPoisoned`], [`SpiError::ScopesQuarantined`] naming
    /// the quarantined and poisoned scopes of `families`, or
    /// [`SpiError::ScopesPoisoned`] naming the poisoned ones when none is
    /// quarantined.
    pub fn check_cross_scope_read_of(&self, families: &[ScopeFamily]) -> Result<(), SpiError> {
        self.check_realm()?;
        let poisoned = self.poisoned_where(|id| families.contains(&id.family));
        let quarantined = self
            .quarantined_where(Some(families))
            .into_iter()
            .map(|(scope, _)| scope)
            .collect();
        Self::refuse_scopes(poisoned, quarantined)
    }

    /// The quarantined scopes of `family`, in key order, each with the id a
    /// call names it by when the realm knows it (`None` while its store name
    /// hashes its key and no call named it) and its refusal: for a read that
    /// cannot tell which of those scopes it needs, since a quarantined
    /// scope's head, and so what it holds, is unknown, and that answers
    /// without them and reports them.
    pub(crate) fn quarantined_of(
        &self,
        family: ScopeFamily,
    ) -> Vec<(Option<ScopeId>, RefusedScope)> {
        self.quarantined_where(Some(&[family]))
            .into_iter()
            .map(|(scope, id)| (id, RefusedScope::of_quarantined(scope.scope, scope.cause)))
            .collect()
    }

    /// The refusal of a cross-scope read that met these scopes.
    fn refuse_scopes(
        poisoned: Vec<PoisonedScope>,
        quarantined: Vec<QuarantinedScope>,
    ) -> Result<(), SpiError> {
        if !quarantined.is_empty() {
            Err(SpiError::ScopesQuarantined {
                quarantined,
                poisoned,
            })
        } else if !poisoned.is_empty() {
            Err(SpiError::ScopesPoisoned { scopes: poisoned })
        } else {
            Ok(())
        }
    }

    /// How many commits settle slowly now, as a watch. A commit counts from
    /// its first retryable answer (`Unavailable`, or `Indeterminate` before
    /// its head is read), or from the moment its first host call outlasts the
    /// host's declared longest commit ([`FenceTiming::max_commit_latency`]),
    /// until its settle ends, however it ends. A commit that waits for a
    /// stopped writer before its first batch counts from its first failed
    /// lease check until that wait ends
    /// ([`Self::lease_before_first_batch`]). An adapter whose calls hold a
    /// gate until their commits settle waits outside that gate's queue while
    /// one counts, so one slow settle does not hold back every other call
    /// behind a queued exclusive waiter.
    #[must_use]
    pub(crate) fn slow_settles(&self) -> tokio::sync::watch::Receiver<usize> {
        self.slow_settles.subscribe()
    }

    /// Refuse a call on a poisoned or quarantined scope (or realm).
    pub fn check_scope(&self, state: &ScopeState) -> Result<(), SpiError> {
        self.check_realm()?;
        match &state.classification {
            Classification::Usable => Ok(()),
            Classification::Poisoned(cause) => Err(SpiError::ScopePoisoned {
                scope: state.id.to_string(),
                cause: cause.clone(),
            }),
            Classification::Quarantined(cause) => Err(SpiError::ScopeQuarantined {
                scope: state.id.to_string(),
                cause: cause.clone(),
            }),
        }
    }

    /// The writer generation of the scope `id`: how often it was recovered
    /// ([`Self::recover_scope`]), zero until then.
    #[must_use]
    pub(crate) fn generation_of(&self, id: &ScopeId) -> u64 {
        #[cfg(any(test, feature = "test-support"))]
        let advanced = lock(&self.generation_advances)
            .get(id)
            .copied()
            .unwrap_or(0);
        #[cfg(not(any(test, feature = "test-support")))]
        let advanced = 0;
        lock(&self.generations).get(id).copied().unwrap_or(0) + advanced
    }

    /// Advance the writer generation of `state`'s scope, whose lock the
    /// caller holds, as a recovery of the scope advances it, and answer its
    /// new number: from here on a call that an adapter checks against an
    /// earlier number ([`Self::check_generation`]) is refused. Test support:
    /// nothing else of a recovery happens. The scope is not read again and
    /// the writer fence is not asked, so the advance is kept beside the
    /// fence's count.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn advance_generation(&self, state: &ScopeState) -> u64 {
        *lock(&self.generation_advances)
            .entry(state.id.clone())
            .or_insert(0) += 1;
        self.generation_of(&state.id)
    }

    /// [`Self::check_generation`] for a caller that names the scope `id`
    /// and does not hold its lock: a read that answers without the scope. A
    /// generation only advances, so a refusal here stands. A pass says only
    /// that the generation had not advanced when it was read.
    pub(crate) fn check_generation_of(&self, id: &ScopeId, held: u64) -> Result<(), SpiError> {
        let current = self.generation_of(id);
        if held == current {
            Ok(())
        } else {
            Err(SpiError::StaleGeneration {
                scope: id.to_string(),
                held,
                current,
            })
        }
    }

    /// Refuse a call on `state`'s scope, whose lock the caller holds, made
    /// by a writer that holds the generation `held` once the scope's
    /// generation advanced.
    pub(crate) fn check_generation(&self, state: &ScopeState, held: u64) -> Result<(), SpiError> {
        self.check_generation_of(&state.id, held)
    }

    /// Whether the writer fence would recover the scope `id` now: the
    /// machine's own answer, asked of a copy of it, so nothing changes.
    /// `false` for a scope that refuses nothing, and whenever the fence
    /// would not recover it: the writer is not live, or it holds no token
    /// above the one it held when the scope was poisoned, or the scope was
    /// poisoned for a cause a reload does not lift, or it is quarantined.
    ///
    /// Asked without the scope's lock, by a caller that decides whether to
    /// take the scope at all. The answer binds nothing: a recovery asks
    /// again once it holds the lock ([`Self::check_recoverable`]), and its
    /// last step is the fence's own ([`Self::recover_scope`]).
    #[must_use]
    pub(crate) fn recovers_now(&self, id: &ScopeId) -> bool {
        // The window is a clock fact the fence does not read.
        if !self.lease_is_live() {
            return false;
        }
        let key = codec::scope_key(id.family.tag, &id.key);
        let mut copy = lock(&self.writer_fence).machine.fork();
        HostStoreWriterFenceMachineMutator::apply(
            &mut copy,
            FenceInput::RecoverScope { scope: key },
        )
        .is_ok_and(|transition| {
            transition
                .effects()
                .iter()
                .any(|effect| matches!(effect, FenceEffect::ScopeRecovered { .. }))
        })
    }

    /// Whether the writer fence would recover the refused scope `state`
    /// now ([`Self::recovers_now`]), asked under the scope's lock, which the
    /// caller holds. A recovery asks before it reads the store, and that
    /// order is half of the rule, not a saving alone. The fence judges the
    /// token at its own step, the recovery's last. A read of the store made
    /// under the token the scope was poisoned under can miss the batch in
    /// doubt, which the store refuses only from the writer's next token on:
    /// if the writer then acquired again before the fence's step, the fence
    /// would admit what that read took. Asked here first, the recovery
    /// reads only once the writer holds a token above the poison's, and
    /// what it reads is final. A scope the fence does not recover also
    /// costs no store call.
    ///
    /// # Errors
    /// The scope's refusal (or the realm's) when the fence would not
    /// recover it: the writer is not live, or it holds no token above the
    /// one it held when the scope was poisoned, or the scope was poisoned
    /// for a cause a reload does not lift, or it is quarantined.
    pub(crate) fn check_recoverable(&self, state: &ScopeState) -> Result<(), SpiError> {
        let refusal = self.refusal_to_recover(state)?;
        if self.recovers_now(&state.id) {
            Ok(())
        } else {
            Err(refusal)
        }
    }

    /// Recover the poisoned scope `state`, whose lock the caller holds:
    /// `fresh`, the scope's state as the store holds it
    /// ([`Self::reread_scope`]), takes its place, and the scope's writer
    /// generation advances. The caller has put what the store holds for the
    /// scope into its memory before it calls.
    ///
    /// The writer fence decides. It lifts the poison only while the writer
    /// is live under a token above the one it held when the scope was
    /// poisoned, and only for a cause a reload lifts: a commit whose plan or
    /// preparation failed, a batch the store refused or whose outcome stayed
    /// unknown, a call dropped while its change was armed. Once the writer
    /// has acquired again, no batch it sent under the earlier token can
    /// land, so what the store holds for the scope is final.
    ///
    /// This is the last step of a recovery and the only one that changes
    /// what the scope answers. Until it returns `Ok` the scope refuses every
    /// call; from then on the scope is served, and a call checked against an
    /// earlier generation ([`Self::check_generation`]) is refused. Answers
    /// the scope's new generation.
    ///
    /// # Errors
    /// The scope's refusal (or the realm's) when the fence does not recover
    /// it; nothing has changed then.
    pub(crate) fn recover_scope(
        &self,
        state: &mut ScopeState,
        fresh: ScopeState,
    ) -> Result<u64, SpiError> {
        let refusal = self.refusal_to_recover(state)?;
        if fresh.id != state.id || fresh.classification != Classification::Usable {
            return Err(SpiError::Misuse(format!(
                "{} is recovered with a state that is not its own usable one",
                state.id
            )));
        }
        // The window is a clock fact the fence does not read.
        if !self.lease_is_live() {
            return Err(refusal);
        }
        let key = codec::scope_key(state.id.family.tag, &state.id.key);
        let recovered = {
            let mut fence = lock(&self.writer_fence);
            let effects = fence.apply(FenceInput::RecoverScope { scope: key.clone() }, |_| {
                String::new()
            });
            let generation = effects.iter().find_map(|effect| match effect {
                FenceEffect::ScopeRecovered { scope, generation } if *scope == key => {
                    Some(*generation)
                }
                _ => None,
            });
            generation.map(|generation| {
                // With the fence's record, as a poison's text is written.
                lock(&self.generations).insert(state.id.clone(), generation);
                (generation, fence.poisoned.remove(&key))
            })
        };
        let Some((generation, poisoned)) = recovered else {
            return Err(refusal);
        };
        *state = fresh;
        tracing::info!(
            scope = %state.id,
            generation,
            poisoned_for = poisoned.as_ref().map_or("", |scope| scope.cause.as_str()),
            "host store scope recovered: it is served from what the store holds, and writers \
             of its earlier generations are refused"
        );
        Ok(generation)
    }

    /// The refusal a recovery of `state`'s scope answers when it recovers
    /// nothing: the scope's own (or the realm's).
    ///
    /// # Errors
    /// [`SpiError::Misuse`] for a scope that refuses nothing.
    fn refusal_to_recover(&self, state: &ScopeState) -> Result<SpiError, SpiError> {
        match self.check_scope(state) {
            Err(refusal) => Ok(refusal),
            Ok(()) => Err(SpiError::Misuse(format!(
                "{} refuses nothing: there is nothing to recover",
                state.id
            ))),
        }
    }

    fn lease_started(&self) -> Instant {
        *lock(&self.lease_start)
    }

    /// Apply `input` to the writer fence; see [`WriterFence::apply`]. An
    /// input that loses the realm takes every committed view out and wakes
    /// the reads that wait: from then on every call refuses, and no reader
    /// is told a scope's state.
    fn apply_fence(
        &self,
        input: FenceInput,
        loss: impl FnOnce(WriterFenceLostCause) -> String,
    ) -> Vec<FenceEffect> {
        let effects = lock(&self.writer_fence).apply(input, loss);
        if effects
            .iter()
            .any(|effect| matches!(effect, FenceEffect::RealmLost { .. }))
        {
            // The writer fence's lock is let go: the views' lock is never
            // held with it.
            lock(&self.committed_views).clear();
            self.view_published.notify_waiters();
        }
        effects
    }

    /// The refusal of a call once the realm is lost: its recorded cause.
    fn lost_realm(&self) -> SpiError {
        SpiError::RealmPoisoned(self.realm_poisoned().unwrap_or_default())
    }

    /// The writer saw its self-fence window closed: a live writer stops, and
    /// one that is not live writes nothing already.
    fn window_closed(&self) {
        let effects = self.apply_fence(FenceInput::WindowClosed, |_| String::new());
        if effects
            .iter()
            .any(|effect| matches!(effect, FenceEffect::WriterStopped { .. }))
        {
            writer_stopped("the self-fence window closed");
        }
    }

    /// The renew of `token` that started at `started` answered `answer`.
    /// A renew that succeeded counts the window from its start; a stopped
    /// writer resumes on a fresh acquire alone, never on a renew. Returns
    /// whether the realm is lost, which ends the renewal.
    fn renew_answered(
        &self,
        token: FenceToken,
        started: Instant,
        answer: Result<Result<(), HostStoreError>, tokio::time::error::Elapsed>,
    ) -> bool {
        let (outcome, current, failure) = match answer {
            Ok(Ok(())) => (WriterFenceRenewOutcome::Renewed, token, None),
            Ok(Err(HostStoreError::FencedOut { current })) => {
                (WriterFenceRenewOutcome::FencedOut, current, None)
            }
            Ok(Err(error)) => (WriterFenceRenewOutcome::Failed, token, Some(error)),
            Err(_) => (WriterFenceRenewOutcome::TimedOut, token, None),
        };
        // A renew that started once the window had closed may have missed an
        // acquire made meanwhile: it stops the writer instead.
        let in_window = started.duration_since(self.lease_started()) < self.self_fence_window;
        let effects = self.apply_fence(
            FenceInput::RenewAnswered {
                outcome,
                renewed: token.get(),
                current: current.get(),
                in_window,
            },
            |_| format!("fenced out: token {current} superseded token {token}"),
        );
        let mut lost = false;
        for effect in effects {
            match effect {
                FenceEffect::WindowAnchored { .. } => {
                    let mut slot = lock(&self.lease_start);
                    if started > *slot {
                        *slot = started;
                    }
                }
                FenceEffect::WriterStopped { cause } => match (cause, &failure) {
                    (WriterFenceStopCause::WindowClosedBeforeRenew, _) => {
                        writer_stopped("the self-fence window closed before a renew");
                    }
                    (WriterFenceStopCause::RenewTimedOut, _) => writer_stopped("a renew timed out"),
                    (_, Some(error)) => writer_stopped(&format!("a renew failed: {error}")),
                    (_, None) => writer_stopped("a renew failed"),
                },
                FenceEffect::RealmLost { .. } => lost = true,
                _ => {}
            }
        }
        lost
    }

    /// Whether this writer may write: it has not stopped (no failed renew
    /// and no closed window since its last acquire), and its last successful
    /// acquire or renew started less than the self-fence window ago (the
    /// lease minus the host-declared margin,
    /// [`FenceTiming::self_fence_window`]). A local clock read only, no
    /// store I/O.
    #[must_use]
    pub fn lease_is_live(&self) -> bool {
        SelfFence::window(self).is_open()
    }

    /// Make sure this writer may write before a mutation: a no-op while its
    /// window is open, otherwise a fresh fenced acquire (a stopped
    /// holder re-acquires; it never resumes on a later renew).
    ///
    /// # Errors
    /// [`SpiError::LeaseLapsed`] when the acquire fails or times out, or
    /// while the writer waits out a holder that may be its own acquire that
    /// timed out (nothing is poisoned: the caller has not mutated anything
    /// yet), and [`SpiError::RealmPoisoned`] when the realm is lost: another
    /// writer holds it or committed while this one was stopped, or the store
    /// broke its token order.
    pub async fn ensure_lease(&self) -> Result<(), SpiError> {
        self.check_realm()?;
        if self.lease_is_live() {
            return Ok(());
        }
        self.window_closed();
        self.shared_reacquire()?.await
    }

    /// [`Self::ensure_lease`] for a commit whose memory side changed and
    /// that has sent nothing yet ([`Self::commit`]). A failure here can only
    /// poison the commit's scopes, and a re-acquire that fails without
    /// showing another writer says nothing about a batch that never left.
    /// So a failed check is waited out: the commit checks again as soon as
    /// a re-acquire resumes the writer, and once per renew interval
    /// otherwise (each check joins the attempt in flight or starts one), for
    /// at most the commit retry budget after its first failed check. A
    /// check in flight when the budget ends is still waited for. A writer
    /// whose window is open costs the one check, as before.
    ///
    /// While it waits the commit holds its scopes and its adapter's gate,
    /// and no share of the fence gate, which the re-acquire takes whole. It
    /// counts as a slow settle from its first failed check
    /// ([`Self::slow_settles`]), so an exclusive waiter on that gate stays
    /// out of its queue and holds no other call back.
    ///
    /// # Errors
    /// [`SpiError::RealmPoisoned`] at the check that finds the realm lost,
    /// and the last check's failure once the budget ended with the writer
    /// still stopped. The caller poisons the commit's scopes for either, as
    /// for any failure after memory changed.
    async fn lease_before_first_batch(&self) -> Result<(), SpiError> {
        let mut failure = match self.ensure_lease().await {
            Ok(()) => return Ok(()),
            Err(lost @ SpiError::RealmPoisoned(_)) => return Err(lost),
            Err(failure) => failure,
        };
        tracing::warn!(
            error = %failure,
            "host store commit changed memory and sent nothing; it waits for a re-acquire to \
             resume the writer"
        );
        let deadline = Instant::now() + self.config.commit_retry_budget;
        let retry_after = self.timing.renew_interval();
        // A local of this future: the count falls however the wait ends, a
        // dropped call included.
        let _slow = SlowSettle::count(&self.slow_settles);
        loop {
            let now = Instant::now();
            if now >= deadline {
                tracing::warn!(
                    error = %failure,
                    budget = ?self.config.commit_retry_budget,
                    "host store commit sent nothing and no re-acquire resumed the writer within \
                     its retry budget; the commit fails"
                );
                return Err(failure);
            }
            {
                // Listening before the window is read: a writer resumed
                // since the failed check, or during the pause, ends it.
                let mut resumed = std::pin::pin!(self.resumed.notified());
                resumed.as_mut().enable();
                if !self.lease_is_live() {
                    tokio::select! {
                        () = &mut resumed => {}
                        () = tokio::time::sleep(retry_after.min(deadline - now)) => {}
                    }
                }
            }
            failure = match self.ensure_lease().await {
                Ok(()) => return Ok(()),
                Err(lost @ SpiError::RealmPoisoned(_)) => return Err(lost),
                Err(failure) => failure,
            };
        }
    }

    /// The re-acquire every caller of a stopped writer waits on: the one in
    /// flight, or a new one when none is. It runs on a task of its own: a
    /// caller dropped after the host granted a token must not leave that
    /// token unrecorded, or the next renew would answer fenced out. The task
    /// clears the slot as it ends, so the next caller of a writer still
    /// stopped starts the next attempt.
    fn shared_reacquire(&self) -> Result<SharedReacquire, SpiError> {
        use futures::FutureExt as _;
        let mut slot = lock(&self.reacquire_in_flight);
        if let Some(attempt) = slot.as_ref() {
            return Ok(attempt.clone());
        }
        let Some(realm) = self.me.upgrade() else {
            return Err(SpiError::LeaseLapsed("the realm is closing".into()));
        };
        let task = tokio::spawn(async move {
            let _clear = ClearReacquireInFlight(Arc::clone(&realm));
            realm.reacquire().await
        });
        let attempt = async move {
            match task.await {
                Ok(outcome) => outcome,
                Err(error) => Err(SpiError::LeaseLapsed(format!(
                    "the re-acquire task failed: {error}"
                ))),
            }
        }
        .boxed()
        .shared();
        *slot = Some(attempt.clone());
        Ok(attempt)
    }

    /// Acquire the fence again after a stop, and resume only when no other
    /// writer committed in between: a fresh listing (which, after the
    /// acquire, shows every batch committed before it) must match every
    /// version this writer last saw or wrote. A holder this writer does not
    /// know is waited out while an acquire of its own timed out since its
    /// last grant (see the module documentation). The writer fence machine
    /// decides each step; this sends the calls it asks for and reports their
    /// answers.
    async fn reacquire(&self) -> Result<(), SpiError> {
        let _serial = self.renew_gate.lock().await;
        self.reacquire_serialized().await
    }

    /// [`Self::reacquire`] under the renew gate, which the caller holds.
    async fn reacquire_serialized(&self) -> Result<(), SpiError> {
        self.check_realm()?;
        if self.lease_is_live() {
            return Ok(());
        }
        // A live writer whose window closed stops before it re-acquires.
        self.window_closed();
        // An exclusive acquire cannot supersede a holder before its
        // recorded lease ends: make none until then.
        if let Some(waiting) = self.wait_out_holder(Instant::now()) {
            return Err(waiting);
        }
        // No call may be sending a batch with the old token (one that a
        // dropped call left with the host is remembered as unsettled), and
        // the open's listing is over: the open holds the gate until it
        // installed the baseline, or until the writer fence heard that its
        // listing failed (then the fence refuses the re-acquire below: the
        // realm is never served, and there is nothing to compare a listing
        // with).
        let _no_commits = self.fence_gate.write().await;
        let started = Instant::now();
        let Some(mut step) = self.begin_reacquire()? else {
            return Ok(());
        };
        let grant = loop {
            let mode = match step {
                WriterFenceAcquireStep::Exclusive => AcquireMode::Exclusive,
                WriterFenceAcquireStep::TakeoverOwn => AcquireMode::Takeover,
            };
            let sent = Instant::now();
            let acquired =
                tokio::time::timeout(self.config.renew_timeout, self.host.acquire_fence(mode))
                    .await;
            match self.acquire_answered(acquired, sent)? {
                AcquireNext::Takeover => step = WriterFenceAcquireStep::TakeoverOwn,
                AcquireNext::Prove(grant) => break grant,
            }
        };
        let checked = match self.list_versions().await {
            Ok(listed) => match self.listing_matches(&listed) {
                Some(clean) => Ok((listed.heads, clean)),
                None => Err(no_baseline()),
            },
            Err(error) => Err(error),
        };
        let (listed, clean) = match checked {
            Ok(checked) => checked,
            Err(error) => {
                // The grant stays this writer's own: the next re-acquire takes
                // its lease over.
                self.apply_fence(
                    FenceInput::ListingChecked {
                        outcome: WriterFenceListingOutcome::Failed,
                        token: grant.token.get(),
                    },
                    |_| String::new(),
                );
                return Err(error);
            }
        };
        let outcome = if clean {
            WriterFenceListingOutcome::Clean
        } else {
            WriterFenceListingOutcome::ForeignBatch
        };
        let effects = self.apply_fence(
            FenceInput::ListingChecked {
                outcome,
                token: grant.token.get(),
            },
            |_| "another writer committed while this one was stopped; reopen the realm".into(),
        );
        if !effects
            .iter()
            .any(|effect| matches!(effect, FenceEffect::TokenInstalled { .. }))
        {
            return Err(self.lost_realm());
        }
        *lock(&self.known_heads) = Some(listed);
        lock(&self.uncertain).clear();
        // The listing may have outlasted the window counted from the
        // acquire: renew once with the new token and count the window from
        // that renew's start.
        let renew_started = Instant::now();
        let renewed =
            tokio::time::timeout(self.renew_timeout, self.host.renew_fence(grant.token)).await;
        let (outcome, current, failure) = match renewed {
            Ok(Ok(())) => {
                // The window counts from this renew before the writer
                // resumes, so no reader sees it live under the old anchor.
                *lock(&self.lease_start) = renew_started.max(started);
                (WriterFenceRenewOutcome::Renewed, grant.token, None)
            }
            Ok(Err(HostStoreError::FencedOut { current })) => {
                (WriterFenceRenewOutcome::FencedOut, current, None)
            }
            Ok(Err(error)) => (WriterFenceRenewOutcome::Failed, grant.token, Some(error)),
            Err(_) => (WriterFenceRenewOutcome::TimedOut, grant.token, None),
        };
        let effects = self.apply_fence(
            FenceInput::RenewAnswered {
                outcome,
                renewed: grant.token.get(),
                current: current.get(),
                in_window: true,
            },
            |_| {
                format!(
                    "fenced out right after a re-acquire: token {current} superseded token {}",
                    grant.token
                )
            },
        );
        for effect in effects {
            match effect {
                FenceEffect::WriterResumed { .. } => {
                    tracing::info!(
                        token = %grant.token,
                        "host store writer re-acquired the fence and resumes"
                    );
                    // The window is open again: a commit that waited for it
                    // goes on now, not at its own next check.
                    self.resumed.notify_waiters();
                    return Ok(());
                }
                FenceEffect::WriterStopped {
                    cause: WriterFenceStopCause::ResumeRenewTimedOut,
                } => {
                    return Err(SpiError::LeaseLapsed(
                        "the renew after a re-acquire timed out".into(),
                    ));
                }
                FenceEffect::WriterStopped { .. } => {
                    let error = failure
                        .as_ref()
                        .map_or_else(String::new, ToString::to_string);
                    return Err(SpiError::LeaseLapsed(format!(
                        "the renew after a re-acquire failed: {error}"
                    )));
                }
                _ => {}
            }
        }
        Err(self.lost_realm())
    }

    /// Ask the writer fence for a re-acquire of a stopped writer: the
    /// acquire to send first, or `None` when the writer is live again. A
    /// realm whose open failed its listing is refused, typed as a missing
    /// baseline.
    fn begin_reacquire(&self) -> Result<Option<WriterFenceAcquireStep>, SpiError> {
        for effect in self.apply_fence(FenceInput::BeginReacquire, |_| String::new()) {
            match effect {
                FenceEffect::AcquireRequested { step } => return Ok(Some(step)),
                FenceEffect::RequestRefused {
                    reason: WriterFenceRefusal::AlreadyLive,
                } => return Ok(None),
                FenceEffect::RequestRefused {
                    reason: WriterFenceRefusal::OpenListingFailed,
                } => return Err(no_baseline()),
                _ => {}
            }
        }
        match self.check_realm() {
            Err(lost) => Err(lost),
            Ok(()) => Err(SpiError::LeaseLapsed(
                "the writer stopped and its re-acquire could not start".into(),
            )),
        }
    }

    /// Report the answer of an acquire of the re-acquire to the writer fence,
    /// and say what comes next. `sent` is when the acquire was sent: the
    /// store decided its answer at or after it.
    fn acquire_answered(
        &self,
        acquired: Result<Result<FenceGrant, HostStoreError>, tokio::time::error::Elapsed>,
        sent: Instant,
    ) -> Result<AcquireNext, SpiError> {
        let installed = self.fence();
        let own_grant = lock(&self.writer_fence).machine.state().own_grant;
        let (outcome, token, remaining, failure, grant) = match acquired {
            Ok(Ok(grant)) => (
                WriterFenceAcquireOutcome::Granted,
                grant.token,
                Duration::ZERO,
                None,
                Some(grant),
            ),
            Ok(Err(HostStoreError::Held { holder, remaining })) => (
                WriterFenceAcquireOutcome::Held,
                holder,
                // A compliant holder's lease is never longer than the
                // declared one; a longer answer is outside the contract
                // and would put the recorded end past any clock.
                remaining.min(self.timing.lease()),
                Some(HostStoreError::Held { holder, remaining }),
                None,
            ),
            Ok(Err(error)) => (
                WriterFenceAcquireOutcome::Failed,
                FenceToken::new(0),
                Duration::ZERO,
                Some(error),
                None,
            ),
            Err(_) => (
                WriterFenceAcquireOutcome::TimedOut,
                FenceToken::new(0),
                Duration::ZERO,
                None,
                None,
            ),
        };
        // The holder met again after the writer waited out the end it
        // recorded renewed its lease only when that lease now ends more than
        // one renew interval later. The new end is read from when this
        // acquire was sent: the store decided its answer at or after that
        // instant, so an answer that reaches the writer late cannot move the
        // end later, and a store that rounds the remaining lease down only
        // makes it earlier. A holder that renews on schedule moves its end by
        // at least the lease minus one interval (two intervals at least), so
        // a live renewer still reads as moved.
        let lease_moved = outcome == WriterFenceAcquireOutcome::Held
            && lock(&self.writer_fence)
                .waited_until
                .is_some_and(|(waited, until)| {
                    waited == token && sent + remaining > until + self.timing.renew_interval()
                });
        let effects = self.apply_fence(
            FenceInput::AcquireAnswered {
                outcome,
                token: token.get(),
                lease_moved,
            },
            |cause| match cause {
                WriterFenceLostCause::HeldByAnother => {
                    format!("fenced out while stopped: token {token} holds the realm")
                }
                WriterFenceLostCause::HolderRenewed => format!(
                    "fenced out while stopped: token {token} renewed its lease after this writer \
                     waited it out, so another writer holds the realm"
                ),
                WriterFenceLostCause::TokenOrder => match own_grant {
                    Some(own) if token.get() <= own => format!(
                        "the host store broke its token order: it granted token {token}, not \
                         above token {own}, an earlier grant of this writer whose listing \
                         failed, though every grant must answer a token above every earlier \
                         one; reopen the realm"
                    ),
                    _ => format!(
                        "the host store broke its token order: it granted token {token}, not \
                         above the installed token {installed}, though every grant must answer \
                         a token above every earlier one; reopen the realm"
                    ),
                },
                other => format!("the re-acquire lost the realm: {other:?}"),
            },
        );
        for effect in effects {
            match effect {
                FenceEffect::AcquireRequested {
                    step: WriterFenceAcquireStep::TakeoverOwn,
                } => return Ok(AcquireNext::Takeover),
                FenceEffect::GrantReceived { .. } => {
                    if let Some(grant) = grant {
                        return Ok(AcquireNext::Prove(grant));
                    }
                }
                FenceEffect::HolderWaitedOut { .. } => {
                    let timed_out = {
                        let mut fence = lock(&self.writer_fence);
                        fence.waited_until = Some((token, Instant::now() + remaining));
                        fence.machine.state().timed_out
                    };
                    tracing::warn!(
                        token = %token,
                        ?remaining,
                        timed_out,
                        "host store fence is held by a token this writer does not know while \
                         acquires of its own timed out; it may be one of them, granted late, so \
                         the writer waits out its recorded lease and acquires again"
                    );
                    return Err(SpiError::LeaseLapsed(format!(
                        "token {token} holds the fence for {remaining:?} more; it may be an \
                         acquire of this writer that timed out, granted late, so the writer \
                         waits it out"
                    )));
                }
                FenceEffect::WriterStopped {
                    cause: WriterFenceStopCause::ReacquireTimedOut,
                } => {
                    return Err(SpiError::LeaseLapsed(
                        "the writer stopped and a re-acquire timed out".into(),
                    ));
                }
                FenceEffect::WriterStopped { .. } => {
                    let error = failure
                        .as_ref()
                        .map_or_else(String::new, ToString::to_string);
                    return Err(SpiError::LeaseLapsed(format!(
                        "the writer stopped and a re-acquire failed: {error}"
                    )));
                }
                _ => {}
            }
        }
        Err(self.lost_realm())
    }

    /// The refusal of a re-acquire made before the recorded lease of the
    /// holder this writer waits out ends, as of `now`; `None` once it ended
    /// (the writer fence hears so), or when the writer waits out no holder.
    fn wait_out_holder(&self, now: Instant) -> Option<SpiError> {
        let mut fence = lock(&self.writer_fence);
        if fence.phase() != FencePhase::WaitingOut {
            return None;
        }
        if let Some((holder, until)) = fence.waited_until
            && now < until
        {
            return Some(SpiError::LeaseLapsed(format!(
                "the writer waits out the recorded lease of token {holder} ({:?} more): it may \
                 be an acquire of this writer that timed out, granted late",
                until - now
            )));
        }
        fence.apply(FenceInput::LeaseEnded, |_| String::new());
        None
    }

    /// Whether a fresh listing shows only batches this writer wrote: every
    /// scope at the version this writer last saw or wrote, or, for a scope
    /// touched by a batch the host never acknowledged (its outcome unknown,
    /// or its call dropped), part of a complete batch outcome. Surviving
    /// heads must show that batch's version and commit id, and all its
    /// deletions must be absent. The recorded conflicts must match too
    /// ([`listed_conflicts_match`]). `None` while the open has not installed
    /// the baseline: such a listing proves nothing either way.
    fn listing_matches(&self, listed: &Listing) -> Option<bool> {
        // The recorded conflicts, read first: the writer fence's lock is
        // never held with the baseline's.
        let (versions, commit_ids) = {
            let fence = lock(&self.writer_fence);
            let state = fence.machine.state();
            (
                state.quarantine_versions.clone(),
                state.quarantine_commit_ids.clone(),
            )
        };
        let known = lock(&self.known_heads);
        let known = known.as_ref()?;
        let uncertain = lock(&self.uncertain);
        // Rule out a whole batch if even one of its updates is missing.
        // For example, a second writer may delete a binding without ever
        // writing the revocation receipt that this writer sent with it.
        let mut ruled_out = HashSet::new();
        for (key, pending) in &*uncertain {
            for (id, after) in &pending.updates {
                if listed.heads.get(key) != after.as_ref()
                    || (after.is_some() && listed.commit_ids.get(key) != Some(id))
                {
                    ruled_out.insert(id);
                }
            }
        }
        let heads_match = known.keys().chain(listed.heads.keys()).all(|key| {
            listed.heads.get(key) == known.get(key)
                || uncertain.get(key).is_some_and(|pending| {
                    pending
                        .updates
                        .iter()
                        .any(|(id, _)| !ruled_out.contains(id))
                })
        });
        Some(heads_match && listed_conflicts_match(listed, &versions, &commit_ids))
    }

    /// One listing of every scope, as a re-acquire keeps it: each visible
    /// scope's version (a page's heads are dropped as it is read), and every
    /// conflicted scope.
    async fn list_versions(&self) -> Result<Listing, SpiError> {
        let mut listing = Listing::default();
        let kinds = self
            .list_kinds(|kind, kept: &mut KindVersions, page: HeadPage| {
                // The fence gate excludes commits for the full listing.
                // Keep no head bytes or commit ids of settled scopes.
                let uncertain = lock(&self.uncertain);
                for scope in page.heads {
                    let key = (kind, scope.name.as_str().to_string());
                    if uncertain.contains_key(&key) {
                        kept.commit_ids.push((key.1.clone(), scope.head.commit_id));
                    }
                    kept.versions.push((key.1, scope.head.version));
                }
                kept.conflicts.extend(page.conflicts);
            })
            .await?;
        for (kind, kept) in kinds {
            for (name, version) in kept.versions {
                listing.heads.insert((kind, name), version);
            }
            for (name, id) in kept.commit_ids {
                listing.commit_ids.insert((kind, name), id);
            }
            listing.conflicts.extend(kept.conflicts);
        }
        Ok(listing)
    }

    /// One pass over every listed kind: the kinds at once, each kind's
    /// pages in order ([`Self::list_kind`]), so a listing waits for its
    /// slowest kind rather than for the sum of them. `keep` takes each page
    /// into its kind's `T` as the page is read. The first page that fails
    /// fails the whole pass and drops the other kinds' calls; the caller
    /// installs nothing of it, and lists again only after a fresh acquire.
    async fn list_kinds<T: Default>(
        &self,
        keep: impl Fn(ScopeKind, &mut T, HeadPage) + Sync,
    ) -> Result<Vec<(ScopeKind, T)>, SpiError> {
        let keep = &keep;
        let listed =
            futures::future::try_join_all(LISTED_KINDS.map(|kind| self.list_kind(kind, keep)))
                .await?;
        Ok(LISTED_KINDS.into_iter().zip(listed).collect())
    }

    /// Every page of `kind`, page after page, each taken into one `T` by
    /// `keep`: each call's cursor is the `next` of the answer before it, so
    /// a kind never has two pages in flight and no cursor crosses kinds.
    async fn list_kind<T: Default>(
        &self,
        kind: ScopeKind,
        keep: &(impl Fn(ScopeKind, &mut T, HeadPage) + Sync),
    ) -> Result<T, SpiError> {
        let mut kept = T::default();
        let mut after: Option<ScopeName> = None;
        loop {
            let page = self
                .host
                .list_heads(kind, after.as_ref(), LIST_PAGE_HEADS)
                .await?;
            let next = page.next.clone();
            keep(kind, &mut kept, page);
            match next {
                Some(next) => after = Some(next),
                None => return Ok(kept),
            }
        }
    }

    /// Record what a landed batch did to the scope versions this writer
    /// knows. Nothing commits before the open's listing installed them. The
    /// batch's unsettled record goes with it: an acknowledged batch leaves
    /// each of its scopes known at its next version, and a re-acquire
    /// accepts no other.
    fn record_landed(&self, batch: &CommitBatch) {
        let mut known = lock(&self.known_heads);
        let mut uncertain = lock(&self.uncertain);
        for update in batch.updates() {
            let key = (update.scope.kind, update.scope.name.as_str().to_string());
            uncertain.remove(&key);
            let Some(known) = known.as_mut() else {
                continue;
            };
            if update.delete {
                known.remove(&key);
            } else {
                known.insert(key, update.next);
            }
        }
    }

    /// Record a batch whose outcome is not known: each scope it touched
    /// may be at its previous or its next version. Written before the batch
    /// is handed to the host ([`Self::commit_recorded`]) and removed when
    /// the host acknowledges it ([`Self::record_landed`]). It stands after a
    /// settle that ends with the outcome unknown, and after one that never
    /// ends because its call was dropped. A commit's scopes are poisoned by
    /// then (a chunk delete has no scope of its own to poison), and this
    /// record keeps a re-acquire from reading the batch as another writer's.
    fn record_unsettled(&self, batch: &CommitBatch) {
        let mut uncertain = lock(&self.uncertain);
        for update in batch.updates() {
            let key = (update.scope.kind, update.scope.name.as_str().to_string());
            let after = (!update.delete).then_some(update.next);
            uncertain
                .entry(key)
                .or_default()
                .updates
                .push((batch.commit_id().clone(), after));
        }
    }

    /// Commit `batch` ([`Self::commit_settled`]) and record what it did to
    /// the scope versions this writer knows, landed or unknown.
    ///
    /// The batch is recorded as unsettled before it is handed to the host,
    /// and as landed once the settle says so. A call dropped inside the
    /// settle (its task's runtime ended, or the task panicked there) writes
    /// no record of its own; the earlier one stands, as it does for a settle
    /// that ends with the outcome unknown, so a batch the host applied for a
    /// dropped call is not read as another writer's at the next re-acquire.
    ///
    /// Every caller holds a share of the fence gate across this call, and a
    /// listing is compared with these records only while the gate is held
    /// whole: no listing meets the record of a batch whose call still runs.
    async fn commit_recorded(&self, batch: &CommitBatch) -> Result<(), SpiError> {
        self.record_unsettled(batch);
        let outcome = self.commit_settled(batch).await;
        if outcome.is_ok() {
            self.record_landed(batch);
        }
        outcome
    }

    /// Lose the realm to `cause`, in words `text`: every call refuses until
    /// it is reopened. A realm already lost keeps its first cause, and the
    /// refusal names it. A loss the writer fence refuses before the open is
    /// a misuse, and answers so.
    fn poison_realm(&self, cause: WriterFenceLostCause, text: String) -> SpiError {
        let effects = self.apply_fence(FenceInput::Poison { cause }, |_| text.clone());
        refused_loss(&effects, &text).unwrap_or_else(|| self.lost_realm())
    }

    /// Poison one scope: it refuses every call until the realm reopens; a
    /// scope an adapter poisons here is never recovered.
    /// For adapters whose memory may now differ from the host for it. A
    /// scope already poisoned keeps its first cause, and a quarantined one
    /// stays quarantined: its quarantine already refuses everything a
    /// poison refuses.
    pub fn poison(&self, state: &mut ScopeState, cause: &str) {
        self.poison_scope(state, ScopePoisonCause::Adapter, cause);
    }

    /// Poison the whole realm (an adapter rule was broken and the affected
    /// scope could not be singled out).
    pub fn poison_all(&self, cause: String) -> SpiError {
        self.poison_realm(WriterFenceLostCause::AdapterRule, cause)
    }

    /// Poison one scope through the writer fence, `cause` naming the
    /// decision site and `text` the failure: the machine records the first
    /// cause, and `state`, whose lock the caller holds, caches the scope's
    /// classification as the machine then holds it. A scope already
    /// classified keeps its classification; a report before the open, or
    /// once the realm is lost, changes nothing (every call already refuses
    /// with the realm's cause after a loss).
    pub(crate) fn poison_scope(&self, state: &mut ScopeState, cause: ScopePoisonCause, text: &str) {
        // Memory may differ from the host from here on, whatever the fence
        // records: no reader is told the scope's state without its lock.
        self.drop_committed_view(&state.id);
        if state.classification != Classification::Usable {
            return;
        }
        let key = codec::scope_key(state.id.family.tag, &state.id.key);
        let (effects, classification) = {
            let mut fence = lock(&self.writer_fence);
            let effects = fence.apply(
                FenceInput::ScopePoisoned {
                    scope: key.clone(),
                    cause,
                },
                |_| String::new(),
            );
            if effects
                .iter()
                .any(|effect| matches!(effect, FenceEffect::ScopePoisonRecorded { .. }))
            {
                fence.poisoned.insert(
                    key.clone(),
                    PoisonedScope {
                        id: state.id.clone(),
                        cause: text.to_string(),
                    },
                );
            }
            let classification = fence.classification(&key, state.name.as_ref());
            (effects, classification)
        };
        for effect in &effects {
            match effect {
                FenceEffect::ScopePoisonRecorded { .. } => tracing::error!(
                    scope = %state.id,
                    cause = %text,
                    "host store scope poisoned; it refuses until it is recovered or the realm \
                     is reopened"
                ),
                FenceEffect::RequestRefused {
                    reason: WriterFenceRefusal::NotOpened,
                } => tracing::error!(
                    scope = %state.id,
                    cause = %text,
                    "a host store scope poison was reported before the realm opened; a misuse, \
                     ignored"
                ),
                _ => {}
            }
        }
        state.classification = classification;
        // The writer fence has the refusal on record: a read that waits for
        // this scope is woken to answer it, whoever holds the scope.
        self.view_published.notify_waiters();
    }

    /// Renew once per renew interval while the writer runs. A failed renew
    /// stops the writer at once; a stopped writer is renewed no more and
    /// tries a fresh acquire at each tick instead.
    fn spawn_renewal(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let interval = self.timing.renew_interval();
        tokio::spawn(async move {
            let mut ticks =
                tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticks.tick().await;
                let Some(realm) = weak.upgrade() else {
                    return;
                };
                if realm.realm_poisoned().is_some() {
                    return;
                }
                // Renews and re-acquires never overlap: a renew still in
                // flight with an old token cannot meet the new one.
                let _serial = realm.renew_gate.lock().await;
                if !realm.lease_is_live() {
                    realm.window_closed();
                    if let Err(error) = realm.reacquire_serialized().await {
                        tracing::warn!(%error, "host store re-acquire failed; writes stay stopped");
                    }
                    continue;
                }
                let started = Instant::now();
                let token = realm.fence();
                let answer =
                    tokio::time::timeout(realm.renew_timeout, realm.host.renew_fence(token)).await;
                if realm.renew_answered(token, started, answer) {
                    return;
                }
            }
        });
    }

    fn next_token(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn commit_id(&self) -> Result<CommitId, SpiError> {
        CommitId::try_new(format!("{}-{}", self.writer, self.next_token())).map_err(SpiError::Host)
    }

    fn incarnation(&self) -> String {
        format!("{}.{}", self.writer, self.next_token())
    }

    /// List every head at the open ([`Self::list_kinds`]) and install what
    /// the listing shows: the listed heads of each family, the chunk table,
    /// and the scope versions a re-acquire compares with. Every conflicted
    /// scope the listing reports is quarantined, out of the listed heads and
    /// the baseline. Nothing is installed when the listing fails.
    async fn list_all(&self) -> Result<(), SpiError> {
        let mut listed: HashMap<String, Vec<ListedHead>> = HashMap::new();
        let mut chunks: HashMap<String, ChunkMeta> = HashMap::new();
        let mut known: HashMap<(ScopeKind, String), ScopeVersion> = HashMap::new();
        let mut conflicts = Vec::new();
        let kinds = self
            .list_kinds(|_, kept: &mut KindHeads, page: HeadPage| {
                kept.heads.extend(page.heads);
                kept.conflicts.extend(page.conflicts);
            })
            .await?;
        for (kind, kept) in kinds {
            conflicts.extend(kept.conflicts);
            for scope in kept.heads {
                known.insert((kind, scope.name.as_str().to_string()), scope.head.version);
                let Some(tag) = codec::name_tag(&scope.name).map(str::to_string) else {
                    // Not a name this journal writes: leave it alone.
                    continue;
                };
                if tag == CHUNK_TAG {
                    if kind != ScopeKind::Record {
                        return Err(SpiError::Corrupt(format!(
                            "chunk scope {} has kind {kind}",
                            scope.name
                        )));
                    }
                    let head = ChunkHeadV1::decode(&scope.head.head)?;
                    chunks.insert(
                        scope.name.as_str().to_string(),
                        ChunkMeta {
                            version: scope.head.version,
                            owner: head.owner,
                        },
                    );
                    continue;
                }
                let head = ScopeHeadV1::decode(&scope.head.head)?;
                if head.fam != tag || !codec::name_encodes(&scope.name, &tag, &head.key) {
                    return Err(SpiError::Corrupt(format!(
                        "scope {} does not encode its head's family {} and key",
                        scope.name, head.fam
                    )));
                }
                listed.entry(tag).or_default().push(ListedHead {
                    name: scope.name,
                    version: scope.head.version,
                    head,
                });
            }
        }
        *lock(&self.listed) = listed;
        *lock(&self.chunks) = chunks;
        *lock(&self.known_heads) = Some(known);
        for conflict in &conflicts {
            self.quarantine_listed(conflict);
        }
        Ok(())
    }

    /// The open's listing reports `conflict`: record it under its key (the
    /// scope's name without its incarnation, a chunk's full name), and log
    /// it once.
    fn quarantine_listed(&self, conflict: &ScopeConflict) {
        let key = codec::name_key(&conflict.name);
        let commit_ids = conflict
            .commit_ids
            .iter()
            .map(|id| id.as_str().to_string())
            .collect();
        if self.record_quarantine(&key, &conflict.name, conflict.version, commit_ids) {
            tracing::error!(
                scope = %key,
                name = %conflict.name,
                version = conflict.version.get(),
                commit_ids = ?conflict.commit_ids,
                "host store scope quarantined: the store reports two batches at one of its \
                 versions; it refuses every call until it is repaired in the store and the realm \
                 is reopened"
            );
        }
    }

    /// Record the conflicted incarnation `name` of the scope the writer
    /// fence classifies under `key`, at `version`, in the writer fence.
    /// Answers whether the machine recorded something new.
    fn record_quarantine(
        &self,
        key: &str,
        name: &ScopeName,
        version: ScopeVersion,
        commit_ids: BTreeSet<String>,
    ) -> bool {
        let mut fence = lock(&self.writer_fence);
        let effects = fence.apply(
            FenceInput::ScopeQuarantined {
                key: key.to_string(),
                name: name.as_str().to_string(),
                version: version.get(),
                commit_ids,
            },
            |_| String::new(),
        );
        let mut recorded = false;
        for effect in effects {
            if let FenceEffect::ScopeQuarantineRecorded { key, name } = effect {
                fence.quarantined.entry(key).or_default().insert(name);
                recorded = true;
            }
        }
        recorded
    }

    /// Delete chunks whose owner is not a listed scope: garbage of a crash
    /// between a chunk and the batch that would have referenced it, or of a
    /// deleted owner. A quarantined scope still owns its chunks: its
    /// conflicted incarnations count as owners. Best effort; a failure
    /// leaves garbage, not corruption.
    async fn sweep_ownerless_chunks(&self) {
        let mut owners: HashSet<String> = lock(&self.listed)
            .values()
            .flatten()
            .map(|listed| listed.name.as_str().to_string())
            .collect();
        owners.extend(
            lock(&self.writer_fence)
                .machine
                .state()
                .quarantine_versions
                .keys()
                .cloned(),
        );
        let doomed: Vec<(String, ScopeVersion)> = lock(&self.chunks)
            .iter()
            .filter(|(_, meta)| !owners.contains(&meta.owner))
            .map(|(name, meta)| (name.clone(), meta.version))
            .collect();
        for group in doomed.chunks(64) {
            if let Err(error) = self.delete_chunks(group).await {
                tracing::warn!(%error, "could not delete orphaned host store chunks");
                return;
            }
        }
    }

    async fn delete_chunks(&self, chunks: &[(String, ScopeVersion)]) -> Result<(), SpiError> {
        if chunks.is_empty() {
            return Ok(());
        }
        let mut updates = Vec::with_capacity(chunks.len());
        for (name, version) in chunks {
            updates.push(ScopeUpdate {
                scope: ScopeRef::new(
                    ScopeKind::Record,
                    ScopeName::try_new(name.clone()).map_err(SpiError::Host)?,
                ),
                previous: Some(*version),
                next: next_version(Some(*version))?,
                head: None,
                append: Vec::new(),
                truncate_after: None,
                drop_before: None,
                delete: true,
            });
        }
        let _commits = self.fence_gate.read().await;
        let batch = CommitBatch::try_new(self.commit_id()?, self.fence(), updates)?;
        self.commit_recorded(&batch).await?;
        let mut table = lock(&self.chunks);
        for (name, _) in chunks {
            table.remove(name);
        }
        Ok(())
    }

    /// Claim the listed scopes of `family`: register their cells (head
    /// only, bodies unloaded) and answer them in key order. A family is
    /// claimed once per realm: a later claim answers the family's registered
    /// cells, or the first claim's refusal again.
    ///
    /// Each cell starts with its scope's classification. A quarantined
    /// scope of the family whose store name keeps its key verbatim is
    /// claimed as well, with no incarnation, so an adapter that lists the
    /// family names it typed (its cell refuses every call) instead of
    /// leaving it out; one whose name hashes its key is known by that name
    /// only ([`Self::quarantined_scopes`]).
    ///
    /// # Errors
    /// [`SpiError::Corrupt`] when two live incarnations claim one key.
    pub fn claim(&self, family: ScopeFamily) -> Result<Vec<Arc<ScopeCell>>, SpiError> {
        let mut claimed = lock(&self.claimed);
        match claimed.get(family.tag) {
            Some(Ok(())) => return Ok(self.cells_of(family)),
            Some(Err(cause)) => return Err(SpiError::Corrupt(cause.clone())),
            None => {}
        }
        let outcome = self.claim_listed(family);
        claimed.insert(
            family.tag,
            outcome.as_ref().map(|_| ()).map_err(ToString::to_string),
        );
        outcome
    }

    fn cells_of(&self, family: ScopeFamily) -> Vec<Arc<ScopeCell>> {
        let cells = lock(&self.cells);
        let mut found: Vec<(&ScopeId, &Arc<ScopeCell>)> =
            cells.iter().filter(|(id, _)| id.family == family).collect();
        found.sort_by_key(|(id, _)| *id);
        found
            .into_iter()
            .map(|(_, cell)| Arc::clone(cell))
            .collect()
    }

    fn claim_listed(&self, family: ScopeFamily) -> Result<Vec<Arc<ScopeCell>>, SpiError> {
        let listed = lock(&self.listed).remove(family.tag).unwrap_or_default();
        // The claimed lock (the caller's), then the cells lock, then the
        // writer fence's.
        let mut cells = lock(&self.cells);
        let mut claimed = BTreeMap::new();
        for entry in listed {
            if entry.head.fam != family.tag {
                return Err(SpiError::Corrupt(format!(
                    "scope {} names family {}",
                    entry.name, entry.head.fam
                )));
            }
            let id = ScopeId::new(family, entry.head.key.clone());
            if cells.contains_key(&id) || claimed.contains_key(&id) {
                return Err(SpiError::Corrupt(format!(
                    "two live incarnations of {id} exist"
                )));
            }
            // A live incarnation listed beside a conflicted one of its key
            // starts quarantined, and its refusal names both.
            let classification = self.classification_of(&id, Some(&entry.name));
            let mut state =
                ScopeState::from_head(id.clone(), entry.name, entry.version, &entry.head)?;
            state.classification = classification;
            claimed.insert(id, Arc::new(Mutex::new(state)));
        }
        for id in self.quarantined_plain_ids(family) {
            if cells.contains_key(&id) || claimed.contains_key(&id) {
                continue;
            }
            let mut state = ScopeState::empty(id.clone());
            state.classification = self.classification_of(&id, None);
            claimed.insert(id, Arc::new(Mutex::new(state)));
        }
        let mut out = Vec::with_capacity(claimed.len());
        for (id, cell) in claimed {
            cells.insert(id, Arc::clone(&cell));
            out.push(cell);
        }
        Ok(out)
    }

    /// The classification the writer fence holds for the scope `id`, as a
    /// new cell of it caches it; `live` is the incarnation the open listed
    /// for it, which a quarantine's cause names beside the conflicted ones.
    fn classification_of(&self, id: &ScopeId, live: Option<&ScopeName>) -> Classification {
        let key = codec::scope_key(id.family.tag, &id.key);
        lock(&self.writer_fence).classification(&key, live)
    }

    /// The ids of the quarantined scopes of `family` whose store names keep
    /// their keys verbatim.
    fn quarantined_plain_ids(&self, family: ScopeFamily) -> Vec<ScopeId> {
        lock(&self.writer_fence)
            .machine
            .state()
            .quarantined_keys
            .iter()
            .filter_map(|key| codec::plain_key(key, family.tag))
            .map(|key| ScopeId::new(family, key))
            .collect()
    }

    /// The realm's one value of type `T`, created by `init` on first use:
    /// per-realm adapter state (such as the mob adapter's registry of open
    /// storages) without a process-wide registry. A failed `init` stores
    /// nothing. Hold the realm only weakly from `T`: the realm keeps `T`.
    pub async fn extension<T, E, F, Fut>(&self, init: F) -> Result<Arc<T>, E>
    where
        T: Any + Send + Sync,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let mut slots = self.extensions.lock().await;
        if let Some(existing) = slots.get(&TypeId::of::<T>())
            && let Ok(found) = Arc::clone(existing).downcast::<T>()
        {
            return Ok(found);
        }
        let value = Arc::new(init().await?);
        slots.insert(
            TypeId::of::<T>(),
            Arc::clone(&value) as Arc<dyn Any + Send + Sync>,
        );
        Ok(value)
    }

    /// The cell of a scope, created empty (no incarnation) when unknown. A
    /// new cell starts with its scope's classification: a scope quarantined
    /// at the open has no cell until a call needs it, and refuses from that
    /// call on.
    #[must_use]
    pub fn cell(&self, id: &ScopeId) -> Arc<ScopeCell> {
        // The cells lock, then the writer fence's.
        let mut cells = lock(&self.cells);
        if let Some(cell) = cells.get(id) {
            return Arc::clone(cell);
        }
        let mut state = ScopeState::empty(id.clone());
        state.classification = self.classification_of(id, None);
        let cell = Arc::new(Mutex::new(state));
        cells.insert(id.clone(), Arc::clone(&cell));
        cell
    }

    /// Publish `view` as what the committed state of `state`'s scope answers
    /// a reader that does not take the scope.
    ///
    /// The caller holds the scope's lock (`state`), at a moment when the
    /// adapter's memory of the scope is its committed state: a batch was
    /// just adopted, or no call has changed memory since the lock was
    /// taken. What the view holds is the adapter's: of a scope whose body
    /// is still on the host it publishes only what its memory holds without
    /// the body. Nothing is published for a scope that refuses its calls,
    /// and nothing once the realm is lost.
    ///
    /// The realm takes the view out again wherever that state changes or
    /// stops being known (an adopted batch, a poison, a quarantine, the
    /// loss of the realm), and the adapter where its memory of the scope
    /// goes away ([`Self::withdraw_committed_view`]). A view a reader finds
    /// is therefore the scope's committed state, and a scope without one is
    /// read under its lock.
    pub(crate) fn publish_committed_view(
        &self,
        state: &ScopeState,
        view: Arc<dyn Any + Send + Sync>,
    ) {
        if state.classification != Classification::Usable {
            return;
        }
        {
            let mut views = lock(&self.committed_views);
            // Asked under the views' lock. The loss of the realm clears the
            // views after the writer fence has recorded it, so a view
            // published around that moment is either refused here or
            // cleared there: none outlives the loss.
            if lock(&self.writer_fence).phase() == FencePhase::Lost {
                return;
            }
            views.insert(state.id.clone(), view);
        }
        self.view_published.notify_waiters();
    }

    /// Told at the next view any scope of the realm gets
    /// ([`Self::publish_committed_view`]), and when a scope, or the realm,
    /// starts to refuse its calls. A read that waits for a scope creates
    /// this before it looks at the scope's view and at its refusal, so that
    /// a view published, or a refusal recorded, in between still wakes it.
    pub(crate) fn committed_view_published(&self) -> tokio::sync::futures::Notified<'_> {
        self.view_published.notified()
    }

    /// The view published for the scope `id`
    /// ([`Self::publish_committed_view`]), when it has one now.
    pub(crate) fn committed_view(&self, id: &ScopeId) -> Option<Arc<dyn Any + Send + Sync>> {
        #[cfg(test)]
        if let Some(scope) = lock(&self.advance_at_next_view).take_if(|scope| scope == id) {
            *lock(&self.generation_advances).entry(scope).or_insert(0) += 1;
        }
        lock(&self.committed_views).get(id).cloned()
    }

    /// Model the instant a recovered generation becomes visible to a reader
    /// already on the path to the view. The recovered bytes may be identical.
    #[cfg(test)]
    pub(crate) fn advance_at_next_view_for_test(&self, id: ScopeId) {
        *lock(&self.advance_at_next_view) = Some(id);
    }

    /// Take out the view published for `state`'s scope, whose lock the
    /// caller holds: the adapter's memory of the scope goes away.
    pub(crate) fn withdraw_committed_view(&self, state: &ScopeState) {
        self.drop_committed_view(&state.id);
    }

    fn drop_committed_view(&self, id: &ScopeId) {
        lock(&self.committed_views).remove(id);
    }

    /// Take the view of the scope `id` out without its lock: a row's way to
    /// a scope that has none while a call holds it.
    #[cfg(test)]
    pub(crate) fn drop_committed_view_for_test(&self, id: &ScopeId) {
        self.drop_committed_view(id);
    }

    /// The ids of every registered scope of a family, in key order.
    #[must_use]
    pub fn ids_of(&self, family: ScopeFamily) -> Vec<ScopeId> {
        let mut ids: Vec<ScopeId> = lock(&self.cells)
            .keys()
            .filter(|id| id.family == family)
            .cloned()
            .collect();
        ids.sort();
        ids
    }

    /// Lock several scopes in [`ScopeId`] order (deadlock free), once each.
    ///
    /// A scope that is free is taken at once. A call that has to wait is
    /// counted in the realm's hand-over record while it is queued
    /// (`super::handoff`), so the scope's holder lets it go on the release
    /// thread. Dropping this future leaves the queues it joined the same way.
    /// A wait that lasts is reported with what the record says of the scope
    /// then: the store call that holds it, when that call gave its name
    /// (`Self::lock_scopes_for`), or that it was let go and is not taken
    /// yet; and with the call that waits, or that it gave no name, as a
    /// call through this function does.
    pub async fn lock_scopes(&self, ids: &[ScopeId]) -> Vec<ScopeGuard> {
        self.lock_scopes_as(None, ids).await
    }

    /// [`Self::lock_scopes`] for the store call `call`: while it holds a
    /// scope, a call that waits for that scope is told its name. The scopes
    /// must be let go through [`ArmedScopes`], which ends the record.
    pub(crate) async fn lock_scopes_for(
        &self,
        call: &'static str,
        ids: &[ScopeId],
    ) -> Vec<ScopeGuard> {
        self.lock_scopes_as(Some(call), ids).await
    }

    async fn lock_scopes_as(&self, call: Option<&'static str>, ids: &[ScopeId]) -> Vec<ScopeGuard> {
        /// The scopes locked so far: a drop while a later one is waited for
        /// lets them go as a release does.
        struct Locked<'a> {
            record: &'a HandoffRecord,
            guards: Vec<ScopeGuard>,
        }
        impl Drop for Locked<'_> {
            fn drop(&mut self) {
                self.record.release(std::mem::take(&mut self.guards), None);
            }
        }

        let unique: BTreeSet<&ScopeId> = ids.iter().collect();
        let mut locked = Locked {
            record: &self.handoff,
            guards: Vec::with_capacity(unique.len()),
        };
        for id in unique {
            let cell = self.cell(id);
            let guard = match self.handoff.try_or_queue_scope(id, &cell, call) {
                Ok(guard) => guard,
                Err(queued) => {
                    let wait = ScopeWait::new(&self.handoff, id, &cell, call);
                    meerkat_core::slow_await::warn_if_slow(
                        &wait,
                        "host store: wait for a scope",
                        Box::pin(async {
                            let guard = queued.wait(Box::pin(cell.lock_owned())).await;
                            wait.finish();
                            guard
                        }),
                    )
                    .await
                }
            };
            locked.guards.push(guard);
        }
        std::mem::take(&mut locked.guards)
    }

    /// The realm's hand-over record, for an adapter's own gate.
    pub(crate) fn handoff(&self) -> &HandoffRecord {
        &self.handoff
    }

    /// What the host holds for `state`'s scope now, as a state of its own:
    /// the incarnation the writer's last listing shows for the scope, with
    /// its head read again, or no incarnation when that listing shows none.
    /// `state` is left as it is and its classification is not consulted, so
    /// a scope that refuses every call can be read again while it still
    /// refuses. The answered state is usable, and its body is not loaded.
    ///
    /// The incarnation and its version are the ones this writer last saw or
    /// wrote, which a re-acquire replaces with a fresh listing. The head read
    /// here must be at that version: any other is a batch this writer did
    /// not write, and the read is refused.
    ///
    /// # Errors
    /// Host failures; [`SpiError::Corrupt`] when the listing shows two
    /// incarnations of the scope, or the store's head is not the listed one.
    pub(crate) async fn reread_scope(&self, state: &ScopeState) -> Result<ScopeState, SpiError> {
        self.check_realm()?;
        let id = state.id.clone();
        let kind = id.family.kind;
        let key = codec::scope_key(id.family.tag, &id.key);
        let listed: Vec<(String, ScopeVersion)> = {
            let known = lock(&self.known_heads);
            let Some(known) = known.as_ref() else {
                return Err(no_baseline());
            };
            known
                .iter()
                .filter(|((listed_kind, name), _)| {
                    *listed_kind == kind && codec::is_incarnation_of(name, &key)
                })
                .map(|((_, name), version)| (name.clone(), *version))
                .collect()
        };
        let (name, version) = match listed.as_slice() {
            [] => return Ok(ScopeState::empty(id)),
            [(name, version)] => (name.clone(), *version),
            _ => {
                return Err(SpiError::Corrupt(format!(
                    "two live incarnations of {id} exist"
                )));
            }
        };
        let name = ScopeName::try_new(name).map_err(SpiError::Host)?;
        let scope = ScopeRef::new(kind, name.clone());
        let head = match self.host.load_head(&scope).await? {
            Some(head) if head.version == version => head,
            Some(head) => {
                return Err(SpiError::Corrupt(format!(
                    "{scope} is at version {} in the store and at {} in the writer's last listing",
                    head.version.get(),
                    version.get()
                )));
            }
            None => {
                return Err(SpiError::Corrupt(format!(
                    "{scope} is in the writer's last listing at version {} and the store holds \
                     no head for it",
                    version.get()
                )));
            }
        };
        let decoded = ScopeHeadV1::decode(&head.head)?;
        if decoded.fam != id.family.tag || decoded.key != id.key {
            return Err(SpiError::Corrupt(format!(
                "scope {name} does not hold the head of {id}"
            )));
        }
        ScopeState::from_head(id, name, version, &decoded)
    }

    /// The pinned values of `fresh`, the state [`Self::reread_scope`]
    /// answered, chunked ones read and verified, for a recovery. Unlike
    /// [`Self::pinned_values`] a failed read classifies nothing: the scope
    /// that is being recovered is poisoned, and a conflict met here must
    /// leave what the realm knows of it as it is. The error comes back as it
    /// is.
    pub(crate) async fn reread_pinned_values(
        &self,
        fresh: &ScopeState,
    ) -> Result<BTreeMap<String, Arc<Vec<u8>>>, SpiError> {
        self.read_pinned(fresh).await
    }

    /// The body of `fresh`, the state [`Self::reread_scope`] answered, read
    /// and folded as [`Self::load_body`] folds it, for a recovery. A failed
    /// read classifies nothing, as in [`Self::reread_pinned_values`], and
    /// nothing is deleted: a recovery writes nothing before the scope is
    /// served again ([`Self::collect_unreferenced_chunks`] follows it). The
    /// scope counts as loaded once the adapter installed the values and
    /// called [`ScopeState::mark_loaded`].
    pub(crate) async fn reread_body(
        &self,
        fresh: &mut ScopeState,
    ) -> Result<BTreeMap<String, Arc<Vec<u8>>>, SpiError> {
        if fresh.name.is_none() {
            fresh.body = Body::Loaded;
            return Ok(BTreeMap::new());
        }
        let (values, stamps, row_chunks) = self.fold_body(fresh).await?;
        fresh.rows = stamps;
        fresh.row_chunks = row_chunks;
        Ok(values)
    }

    /// Delete the chunks a loaded scope owns and no longer references, as a
    /// body load does once it folded the scope's rows: what a write that
    /// never landed left behind. Best effort. For a scope a recovery loaded
    /// ([`Self::reread_body`]), once it is served again.
    pub(crate) async fn collect_unreferenced_chunks(&self, state: &ScopeState) {
        if state.is_loaded() {
            self.collect_owned_garbage(state).await;
        }
    }

    /// The pinned values of a scope, chunked ones read and verified. A
    /// poisoned or quarantined scope refuses first, as every call on it
    /// does, and a chunk whose load answers a typed conflict quarantines the
    /// scope ([`Self::load_body`]).
    pub async fn pinned_values(
        &self,
        state: &mut ScopeState,
    ) -> Result<BTreeMap<String, Arc<Vec<u8>>>, SpiError> {
        self.check_scope(state)?;
        match self.read_pinned(state).await {
            Ok(values) => Ok(values),
            Err(error) => Err(self.load_failed(state, error)),
        }
    }

    async fn read_pinned(
        &self,
        state: &ScopeState,
    ) -> Result<BTreeMap<String, Arc<Vec<u8>>>, SpiError> {
        let mut out = BTreeMap::new();
        for (key, pinned) in &state.pinned {
            let value = match pinned {
                Pinned::Inline(bytes) => Arc::clone(bytes),
                Pinned::Chunk(chunk) => Arc::new(self.read_chunk(chunk).await?),
            };
            out.insert(key.clone(), value);
        }
        Ok(out)
    }

    /// Fold the scope's rows into its row entries (a body loads when
    /// Core opens the scope). A chunked entry's value is read once the
    /// whole window is folded, and only for an entry that survives it: a
    /// commit that replaces or removes a chunked entry deletes the chunk in
    /// the same batch, while the superseded row stays in the window until a
    /// checkpoint drops it. Unreferenced chunks the scope owns are deleted
    /// afterwards, best effort. The scope counts as loaded only once the
    /// adapter has installed the answered values in its memory and called
    /// [`ScopeState::mark_loaded`], so a call dropped in between leaves it
    /// unloaded and the next call loads it again.
    ///
    /// A read that answers a typed conflict, of the scope's own rows or of a
    /// chunk it references, quarantines the scope, never poisons it: nothing
    /// of the load reached memory. The call answers
    /// [`SpiError::ScopeQuarantined`], and so does every later call on it.
    pub async fn load_body(
        &self,
        state: &mut ScopeState,
    ) -> Result<BTreeMap<String, Arc<Vec<u8>>>, SpiError> {
        self.check_scope(state)?;
        if state.name.is_none() {
            state.body = Body::Loaded;
            return Ok(BTreeMap::new());
        }
        let (values, stamps, row_chunks) = match self.fold_body(state).await {
            Ok(folded) => folded,
            Err(error) => return Err(self.load_failed(state, error)),
        };
        state.rows = stamps;
        state.row_chunks = row_chunks;
        self.collect_owned_garbage(state).await;
        Ok(values)
    }

    /// Fold a scope's rows without loading its body: the first half of
    /// [`Self::load_body`]. The chunk of no entry is read, so a caller that
    /// asks only which entries the scope holds reads the scope's rows (and
    /// the chunks its rows spilled to) and nothing else. `state` stays as it
    /// was, unloaded; [`Self::load_folded`] finishes the load.
    ///
    /// A poisoned or quarantined scope refuses first, and a read that
    /// answers a typed conflict quarantines the scope, as in
    /// [`Self::load_body`].
    pub(crate) async fn fold_rows_of(
        &self,
        state: &mut ScopeState,
    ) -> Result<FoldedRows, SpiError> {
        self.check_scope(state)?;
        match self.fold_rows(state).await {
            Ok(folded) => Ok(FoldedRows { folded }),
            Err(error) => Err(self.load_failed(state, error)),
        }
    }

    /// Finish the load [`Self::fold_rows_of`] began for `state`, which the
    /// caller kept locked since: read the entries kept as chunks and answer
    /// the body as [`Self::load_body`] does. The scope counts as loaded only
    /// once the adapter installed the values and called
    /// [`ScopeState::mark_loaded`].
    pub(crate) async fn load_folded(
        &self,
        state: &mut ScopeState,
        rows: FoldedRows,
    ) -> Result<BTreeMap<String, Arc<Vec<u8>>>, SpiError> {
        let (values, stamps, row_chunks) = match self.read_entry_chunks(rows.folded).await {
            Ok(folded) => folded,
            Err(error) => return Err(self.load_failed(state, error)),
        };
        state.rows = stamps;
        state.row_chunks = row_chunks;
        self.collect_owned_garbage(state).await;
        Ok(values)
    }

    /// The body of a scope that has an incarnation, read and folded: its
    /// values, its stamps and the chunks its rows spill to.
    async fn fold_body(&self, state: &ScopeState) -> Result<FoldedBody, SpiError> {
        let folded = self.fold_rows(state).await?;
        self.read_entry_chunks(folded).await
    }

    /// The rows of a scope that has an incarnation, read and folded into its
    /// row entries: the values kept inline, every entry's stamp, and the
    /// chunks the rows spill to. An entry kept as a chunk has its stamp and
    /// no value yet ([`Self::read_entry_chunks`]).
    async fn fold_rows(&self, state: &ScopeState) -> Result<FoldedBody, SpiError> {
        let Some(name) = state.name.clone() else {
            return Ok((BTreeMap::new(), BTreeMap::new(), Vec::new()));
        };
        let scope = ScopeRef::new(state.id.family.kind, name.clone());
        let mut values: BTreeMap<String, Arc<Vec<u8>>> = BTreeMap::new();
        let mut stamps: BTreeMap<String, Stamp> = BTreeMap::new();
        let mut row_chunks = Vec::new();
        let mut index = state.window.s;
        while index < state.window.e {
            let want = usize::try_from(state.window.e - index)
                .unwrap_or(READ_PAGE_ROWS)
                .min(READ_PAGE_ROWS);
            let rows = self
                .host
                .read_rows(&scope, RowIndex::new(index), want)
                .await?;
            if rows.is_empty() {
                return Err(SpiError::Corrupt(format!(
                    "{scope} rows end at {index}, before its head's window end {}",
                    state.window.e
                )));
            }
            for row in &rows {
                for op in codec::decode_row(row.as_bytes())? {
                    match op {
                        RowOp::Spill(chunk) => {
                            let packed = self.read_chunk(&chunk).await?;
                            for inner in codec::unpack_rows(&packed)? {
                                for op in codec::decode_row(&inner)? {
                                    if matches!(op, RowOp::Spill(_)) {
                                        return Err(SpiError::Corrupt(format!(
                                            "{scope} nests a spill inside a spill"
                                        )));
                                    }
                                    Self::fold(op, &mut values, &mut stamps)?;
                                }
                            }
                            row_chunks.push((index, chunk));
                        }
                        op => Self::fold(op, &mut values, &mut stamps)?,
                    }
                }
                index += 1;
            }
        }
        Ok((values, stamps, row_chunks))
    }

    /// Read the value of every entry a fold left as a chunk: the second half
    /// of a body's read. Only an entry that survived the whole window is
    /// read.
    async fn read_entry_chunks(&self, folded: FoldedBody) -> Result<FoldedBody, SpiError> {
        let (mut values, mut stamps, row_chunks) = folded;
        for (key, stamp) in &mut stamps {
            if let Some(chunk) = &stamp.chunk {
                let value = Arc::new(self.read_chunk(chunk).await?);
                stamp.shared = Some(Arc::clone(&value));
                values.insert(key.clone(), value);
            }
        }
        Ok((values, stamps, row_chunks))
    }

    /// A load of `state`'s scope failed with `error`. A typed conflict, of
    /// the scope's own rows or of a chunk it references, quarantines the
    /// scope ([`Self::quarantine_at_load`]) and answers its refusal; any
    /// other failure comes back unchanged.
    fn load_failed(&self, state: &mut ScopeState, error: SpiError) -> SpiError {
        match error {
            SpiError::Host(HostStoreError::Conflict {
                scope,
                current: Some(version),
            }) => self.quarantine_at_load(state, &scope, version),
            other => other,
        }
    }

    /// A load of `state`'s scope met a typed conflict: `conflicted`, the
    /// scope itself or a chunk it references, holds two batches at
    /// `version`. The scope is quarantined under its key, recorded with the
    /// conflicted name: for its own conflict that name is its own; for a
    /// chunk's, the chunk's own entry is recorded too. The conflicted
    /// incarnation, the scope's own or the chunk, is quarantined for its own
    /// conflict, so it leaves the baseline, as the open's listing would have
    /// left it out; a chunk's owner stays in it, its head unchanged (its
    /// record names the chunk, never itself). `state` caches the
    /// classification the machine then holds. Answers the call's refusal.
    fn quarantine_at_load(
        &self,
        state: &mut ScopeState,
        conflicted: &ScopeRef,
        version: ScopeVersion,
    ) -> SpiError {
        self.drop_committed_view(&state.id);
        let key = codec::scope_key(state.id.family.tag, &state.id.key);
        let own = state.name.as_ref() == Some(&conflicted.name);
        if !own {
            self.record_quarantine(
                &codec::name_key(&conflicted.name),
                &conflicted.name,
                version,
                BTreeSet::new(),
            );
        }
        let recorded = self.record_quarantine(&key, &conflicted.name, version, BTreeSet::new());
        if let Some(known) = lock(&self.known_heads).as_mut() {
            known.remove(&(conflicted.kind, conflicted.name.as_str().to_string()));
        }
        state.classification = lock(&self.writer_fence).classification(&key, state.name.as_ref());
        // The writer fence has the refusal on record: a read that waits for
        // this scope is woken to answer it.
        self.view_published.notify_waiters();
        if recorded {
            tracing::error!(
                scope = %state.id,
                conflicted = %conflicted.name,
                version = version.get(),
                "host store scope quarantined: a load met two batches at one version; it refuses \
                 every call until it is repaired in the store and the realm is reopened"
            );
        }
        match self.check_scope(state) {
            Err(refusal) => refusal,
            // The writer fence recorded nothing (the realm has not opened):
            // the load's own failure answers.
            Ok(()) => SpiError::Host(HostStoreError::Conflict {
                scope: conflicted.clone(),
                current: Some(version),
            }),
        }
    }

    /// Fold one row op into the entries. A chunked entry gets its stamp
    /// here; [`Self::load_body`] reads its value after the fold.
    fn fold(
        op: RowOp,
        values: &mut BTreeMap<String, Arc<Vec<u8>>>,
        stamps: &mut BTreeMap<String, Stamp>,
    ) -> Result<(), SpiError> {
        match op {
            RowOp::Delete(key) => {
                values.remove(&key);
                stamps.remove(&key);
            }
            RowOp::Put(key, value) => {
                let stamp = Stamp {
                    digest: codec::sha256(&value),
                    len: value.len() as u64,
                    chunk: None,
                    shared: (value.len() >= SHARED_STAMP_MIN).then(|| Arc::clone(&value)),
                    op_bytes: op_bytes(&key, value.len()),
                };
                stamps.insert(key.clone(), stamp);
                values.insert(key, value);
            }
            RowOp::PutChunk(key, chunk) => {
                let stamp = Stamp {
                    digest: chunk.sha256,
                    len: chunk.len,
                    op_bytes: op_bytes(&key, chunk.name.as_str().len() + 40),
                    chunk: Some(chunk),
                    shared: None,
                };
                values.remove(&key);
                stamps.insert(key, stamp);
            }
            RowOp::Reset => {
                values.clear();
                stamps.clear();
            }
            RowOp::Spill(_) => {
                return Err(SpiError::Corrupt("an unexpected spill".into()));
            }
        }
        Ok(())
    }

    /// Delete chunks this scope owns but no longer references (a crash
    /// between their write and the referencing batch). Best effort. The
    /// deletes run on a task of their own, which the caller awaits: a caller
    /// dropped meanwhile leaves no landed delete unrecorded.
    async fn collect_owned_garbage(&self, state: &ScopeState) {
        let Some(name) = state.name.as_ref() else {
            return;
        };
        let referenced: HashSet<String> = state
            .chunk_refs()
            .into_iter()
            .map(|chunk| chunk.name.as_str().to_string())
            .collect();
        let garbage: Vec<(String, ScopeVersion)> = lock(&self.chunks)
            .iter()
            .filter(|(chunk, meta)| meta.owner == name.as_str() && !referenced.contains(*chunk))
            .map(|(chunk, meta)| (chunk.clone(), meta.version))
            .collect();
        if garbage.is_empty() {
            return;
        }
        let Some(realm) = self.me.upgrade() else {
            return;
        };
        let scope = state.id.to_string();
        let deletes = tokio::spawn(async move {
            for group in garbage.chunks(64) {
                if let Err(error) = realm.delete_chunks(group).await {
                    tracing::warn!(%scope, %error, "could not delete unreferenced host store chunks");
                    return;
                }
            }
        });
        if let Err(error) = deletes.await {
            tracing::warn!(%error, "the host store chunk delete task failed");
        }
    }

    async fn read_chunk(&self, chunk: &ChunkRef) -> Result<Vec<u8>, SpiError> {
        let scope = ScopeRef::new(ScopeKind::Record, chunk.name.clone());
        let head = match self.host.load_head(&scope).await? {
            Some(head) => ChunkHeadV1::decode(&head.head)?,
            None => {
                return Err(SpiError::Corrupt(format!(
                    "chunk {} is referenced but missing",
                    chunk.name
                )));
            }
        };
        if !head.done || head.len != chunk.len || codec::unhex32(&head.sha)? != chunk.sha256 {
            return Err(SpiError::Corrupt(format!(
                "chunk {} is incomplete or differs from its reference",
                chunk.name
            )));
        }
        let mut bytes = Vec::with_capacity(usize::try_from(head.len).unwrap_or(0));
        let mut index = 0_u64;
        while index < head.n {
            let want = usize::try_from(head.n - index)
                .unwrap_or(READ_PAGE_ROWS)
                .min(READ_PAGE_ROWS);
            let rows = self
                .host
                .read_rows(&scope, RowIndex::new(index), want)
                .await?;
            if rows.is_empty() {
                return Err(SpiError::Corrupt(format!(
                    "chunk {} ends before its {} rows",
                    chunk.name, head.n
                )));
            }
            for row in &rows {
                bytes.extend_from_slice(row.as_bytes());
            }
            index += rows.len() as u64;
        }
        if bytes.len() as u64 != chunk.len || codec::sha256(&bytes) != chunk.sha256 {
            return Err(SpiError::Corrupt(format!(
                "chunk {} does not match its digest",
                chunk.name
            )));
        }
        Ok(bytes)
    }

    /// Commit one call's changes to its locked scopes as ONE batch (plus the
    /// chunk batches that must land first), before the call answers.
    ///
    /// The lease is checked once more before the first batch. A writer that
    /// stopped since the call's own check is waited for there, for at most
    /// the commit retry budget: nothing was sent yet, so a re-acquire that
    /// fails without showing another writer does not cost the call its
    /// scopes while a later one may still resume the writer.
    ///
    /// # Errors
    /// The memory side already changed, so every failure poisons what may
    /// now differ from the host: a failed or unknown batch poisons the
    /// scopes it would have changed (not the ones only locked to read), a
    /// failure before any batch was sent poisons every scope whose delta
    /// names an entry (a writer still stopped when that wait ends is one),
    /// and a fence loss poisons the realm.
    pub async fn commit(
        &self,
        scopes: &mut [&mut ScopeState],
        deltas: Vec<ScopeDelta>,
    ) -> Result<(), SpiError> {
        if scopes.len() != deltas.len() {
            return Err(SpiError::Misuse(
                "a commit pairs every locked scope with one delta".into(),
            ));
        }
        let changed: Vec<usize> = deltas
            .iter()
            .enumerate()
            .filter(|(_, delta)| !delta.is_empty())
            .map(|(index, _)| index)
            .collect();
        let mut plans = match self.plan_all(scopes, deltas) {
            Ok(plans) => plans,
            Err(error) => {
                // Memory already changed and no batch was sent: every scope
                // with a change may now differ from the host.
                let cause = error.to_string();
                for index in changed {
                    self.poison_scope(&mut *scopes[index], ScopePoisonCause::PlanFailed, &cause);
                }
                return Err(error);
            }
        };
        if plans.is_empty() {
            return Ok(());
        }
        // No batch has left. A stopped writer needs the gate exclusively
        // to resume, so wait before taking it. Once a batch can leave,
        // keep its token through adoption or poison, including a drop.
        let (outcome, _commits) = match self.lease_before_first_batch().await {
            Err(error) => (Err(error), None),
            Ok(()) => {
                let commits = self.fence_gate.read().await;
                let mut pending = PendingCommit {
                    realm: self,
                    scopes,
                    changed: &changed,
                };
                let result = self.write_plans(&mut plans).await;
                pending.changed = &[];
                (result, Some(commits))
            }
        };
        match outcome {
            Ok(()) => {
                for plan in plans {
                    let state = &mut *scopes[plan.index];
                    self.adopt(state, plan);
                }
                Ok(())
            }
            Err(error) => {
                let cause = error.to_string();
                let site = match &error {
                    SpiError::UnsettledAtFenceWindow { .. }
                    | SpiError::UnsettledPastRetryBudget { .. } => ScopePoisonCause::Unsettled,
                    _ => ScopePoisonCause::Refused,
                };
                for plan in &plans {
                    self.poison_scope(&mut *scopes[plan.index], site, &cause);
                }
                if matches!(error, SpiError::Host(HostStoreError::FencedOut { .. })) {
                    return Err(self.poison_realm(WriterFenceLostCause::FencedOutCommit, cause));
                }
                Err(error)
            }
        }
    }

    fn plan_all(
        &self,
        scopes: &[&mut ScopeState],
        deltas: Vec<ScopeDelta>,
    ) -> Result<Vec<ScopePlan>, SpiError> {
        self.check_realm()?;
        for state in scopes {
            self.check_scope(state)?;
            if state.body != Body::Loaded {
                return Err(SpiError::Misuse(format!(
                    "{} is committed before its body was loaded",
                    state.id
                )));
            }
        }
        let mut plans = Vec::new();
        for (index, (state, delta)) in scopes.iter().zip(deltas).enumerate() {
            if let Some(plan) = self.plan(index, state, delta)? {
                plans.push(plan);
            }
        }
        Ok(plans)
    }

    async fn write_plans(&self, plans: &mut [ScopePlan]) -> Result<(), SpiError> {
        self.fit_batch(plans)?;
        for plan in &*plans {
            for chunk in &plan.new_chunks {
                self.write_chunk(chunk).await?;
            }
        }
        let mut updates = Vec::new();
        let mut dead: BTreeMap<String, ScopeVersion> = BTreeMap::new();
        {
            let table = lock(&self.chunks);
            for plan in &*plans {
                for chunk in &plan.dead_chunks {
                    if let Some(meta) = table.get(chunk.name.as_str()) {
                        dead.insert(chunk.name.as_str().to_string(), meta.version);
                    }
                }
            }
        }
        for plan in &*plans {
            updates.push(if plan.delete {
                ScopeUpdate {
                    scope: plan.scope.clone(),
                    previous: plan.previous,
                    next: plan.next,
                    head: None,
                    append: Vec::new(),
                    truncate_after: None,
                    drop_before: None,
                    delete: true,
                }
            } else {
                ScopeUpdate {
                    scope: plan.scope.clone(),
                    previous: plan.previous,
                    next: plan.next,
                    head: Some(plan_head_of(plan)?),
                    append: plan.rows.clone(),
                    truncate_after: None,
                    drop_before: plan
                        .checkpoint
                        .then(|| RowIndex::new(plan_window_of(plan).s)),
                    delete: false,
                }
            });
        }
        for (name, version) in &dead {
            updates.push(ScopeUpdate {
                scope: ScopeRef::new(
                    ScopeKind::Record,
                    ScopeName::try_new(name.clone()).map_err(SpiError::Host)?,
                ),
                previous: Some(*version),
                next: next_version(Some(*version))?,
                head: None,
                append: Vec::new(),
                truncate_after: None,
                drop_before: None,
                delete: true,
            });
        }
        let bytes = updates
            .iter()
            .map(ScopeUpdate::payload_bytes)
            .fold(0, usize::saturating_add);
        if bytes > MAX_BATCH_BYTES {
            let heads = updates
                .iter()
                .map(|update| update.head.as_ref().map_or(0, Vec::len))
                .fold(0, usize::saturating_add);
            return Err(SpiError::TooLarge {
                head_bytes: heads,
                row_bytes: bytes.saturating_sub(heads),
                budget: MAX_BATCH_BYTES,
            });
        }
        let batch = CommitBatch::try_new(self.commit_id()?, self.fence(), updates)?;
        self.commit_recorded(&batch).await?;
        let mut table = lock(&self.chunks);
        for name in dead.keys() {
            table.remove(name);
        }
        Ok(())
    }

    /// Commit `batch`, settling an unknown or unavailable outcome by
    /// retrying the same batch (same commit id) and by reading the first
    /// scope's head, within the retry budget, pausing before each retry as
    /// [`commit_retry_pause`] says. From its first retryable answer, or once
    /// its first call outlasts the host's declared longest commit, the
    /// settle counts in [`Self::slow_settles`] until it ends.
    ///
    /// The shared fence gate pins the batch's token until settlement, but
    /// a renew can still stop the writer. Ask the fence owner before
    /// every send, including the first send of each chunk and the final
    /// head. A closed window stops the settle with
    /// [`SpiError::UnsettledAtFenceWindow`]. A head read that shows the batch
    /// still settles it as landed, whenever it is made. A
    /// settle whose retry budget runs out first stops with
    /// [`SpiError::UnsettledPastRetryBudget`], its outcome unknown the same
    /// way.
    async fn commit_settled(&self, batch: &CommitBatch) -> Result<(), SpiError> {
        let deadline = Instant::now() + self.config.commit_retry_budget;
        // A local of this future: it drops on every return below, and with
        // the future when the caller drops the settle mid-way.
        let mut slow: Option<SlowSettle<'_>> = None;
        let mut attempt: u32 = 0;
        let mut last: Option<HostStoreError> = None;
        loop {
            // select! may yield for cooperative scheduling before it polls
            // either branch. Ask the writer once, on the first poll of this
            // attempt, and enter the host in that same poll. A later poll
            // settles the call already handed off, even after a stop.
            let mut call = std::pin::pin!(async move {
                self.check_realm()?;
                let pinned = batch.fence().get();
                let effects = {
                    let mut fence = lock(&self.writer_fence);
                    let in_window = self.lease_started().elapsed() < self.self_fence_window;
                    fence.apply(FenceInput::DispatchBatch { pinned, in_window }, |_| {
                        "unexpected realm loss during batch dispatch".to_owned()
                    })
                };
                if !matches!(effects.as_slice(), [FenceEffect::BatchDispatchGranted { pinned: authorized }] if *authorized == pinned)
                {
                    return Err(SpiError::UnsettledAtFenceWindow {
                        token: batch.fence(),
                        attempts: attempt,
                        last,
                    });
                }
                Ok(self.host.commit(batch).await)
            });
            let answer = if slow.is_some() {
                call.await
            } else {
                tokio::select! {
                    biased;
                    answer = &mut call => answer,
                    () = tokio::time::sleep(self.timing.max_commit_latency()) => {
                        slow = Some(SlowSettle::count(&self.slow_settles));
                        call.await
                    }
                }
            }?;
            let error = match answer {
                Ok(()) => return Ok(()),
                Err(HostStoreError::Indeterminate(detail)) => {
                    slow.get_or_insert_with(|| SlowSettle::count(&self.slow_settles));
                    if self.landed(batch).await {
                        return Ok(());
                    }
                    HostStoreError::Indeterminate(detail)
                }
                Err(HostStoreError::Unavailable(detail)) => {
                    slow.get_or_insert_with(|| SlowSettle::count(&self.slow_settles));
                    HostStoreError::Unavailable(detail)
                }
                Err(other) => return Err(SpiError::Host(other)),
            };
            attempt = attempt.saturating_add(1);
            let backoff = commit_retry_pause(batch.commit_id(), attempt);
            if Instant::now() + backoff >= deadline {
                return Err(SpiError::UnsettledPastRetryBudget {
                    attempts: attempt,
                    last: error,
                });
            }
            last = Some(error);
            tokio::time::sleep(backoff).await;
        }
    }

    /// A surviving head identifies the whole atomic batch. A deletion
    /// alone cannot distinguish this writer from a later one, so only
    /// use absence for a delete-only batch within this writer's window.
    async fn landed(&self, batch: &CommitBatch) -> bool {
        let updates = batch.updates();
        if let Some(update) = updates.iter().find(|update| !update.delete) {
            return matches!(self.host.load_head(&update.scope).await,
                Ok(Some(head)) if head.version == update.next && head.commit_id == *batch.commit_id());
        }

        let Some(deleted) = updates.first() else {
            return false;
        };
        matches!(self.host.load_head(&deleted.scope).await, Ok(None))
            && self.fence() == batch.fence()
            && self.lease_is_live()
    }

    async fn write_chunk(&self, pending: &PendingChunk) -> Result<(), SpiError> {
        let scope = ScopeRef::new(ScopeKind::Record, pending.chunk.name.clone());
        let pieces: Vec<&[u8]> = if pending.bytes.is_empty() {
            Vec::new()
        } else {
            pending.bytes.chunks(MAX_ROW_BYTES).collect()
        };
        let total = pieces.len() as u64;
        let groups: Vec<&[&[u8]]> = if pieces.is_empty() {
            vec![&[][..]]
        } else {
            pieces.chunks(CHUNK_ROWS_PER_BATCH).collect()
        };
        let last_group = groups.len().saturating_sub(1);
        let mut previous: Option<ScopeVersion> = None;
        let mut head = ChunkHeadV1 {
            f: FORMAT_V1,
            owner: pending.owner.as_str().to_string(),
            len: pending.chunk.len,
            sha: codec::hex(&pending.chunk.sha256),
            n: total,
            done: false,
        };
        for (index, group) in groups.into_iter().enumerate() {
            head.done = index == last_group;
            let mut append = Vec::with_capacity(group.len());
            for piece in group {
                append.push(Row::try_new(piece.to_vec())?);
            }
            let next = next_version(previous)?;
            let update = ScopeUpdate {
                scope: scope.clone(),
                previous,
                next,
                head: Some(head.encode()?),
                append,
                truncate_after: None,
                drop_before: None,
                delete: false,
            };
            let batch = CommitBatch::try_new(self.commit_id()?, self.fence(), vec![update])?;
            self.commit_recorded(&batch).await?;
            previous = Some(next);
            lock(&self.chunks).insert(
                pending.chunk.name.as_str().to_string(),
                ChunkMeta {
                    version: next,
                    owner: pending.owner.as_str().to_string(),
                },
            );
        }
        Ok(())
    }

    fn new_chunk(&self, owner: &ScopeName, value: &Arc<Vec<u8>>) -> Result<PendingChunk, SpiError> {
        let name = codec::scope_name(CHUNK_TAG, owner.as_str(), &self.incarnation())?;
        Ok(PendingChunk {
            chunk: ChunkRef {
                name,
                len: value.len() as u64,
                sha256: codec::sha256(value),
            },
            owner: owner.clone(),
            bytes: Arc::clone(value),
        })
    }

    /// Plan one scope's update, or `None` when nothing changes.
    fn plan(
        &self,
        index: usize,
        state: &ScopeState,
        delta: ScopeDelta,
    ) -> Result<Option<ScopePlan>, SpiError> {
        let family = state.id.family;
        // Resolve the delta into explicit changes, and whether it is a full
        // image eligible for a checkpoint.
        let (changes, full) = match delta {
            ScopeDelta::Changes(changes) => (changes, None),
            ScopeDelta::Full(image) => {
                let mut changes: Vec<(String, Option<Arc<Vec<u8>>>)> = state
                    .pinned
                    .keys()
                    .chain(state.rows.keys())
                    .filter(|key| !image.contains_key(*key))
                    .map(|key| (key.clone(), None))
                    .collect();
                changes.extend(
                    image
                        .iter()
                        .map(|(key, value)| (key.clone(), Some(Arc::clone(value)))),
                );
                (changes, Some(image))
            }
        };
        let mut pinned_after = state.pinned.clone();
        let mut row_changes: Vec<(String, Option<Arc<Vec<u8>>>)> = Vec::new();
        let mut changed_pins = false;
        for (key, value) in changes {
            if family.is_pinned(&key) {
                match value {
                    None => {
                        if pinned_after.remove(&key).is_some() {
                            changed_pins = true;
                        }
                    }
                    Some(value) => {
                        let same = match state.pinned.get(&key) {
                            Some(Pinned::Inline(old)) => old.as_slice() == value.as_slice(),
                            Some(Pinned::Chunk(chunk)) => {
                                chunk.len == value.len() as u64
                                    && chunk.sha256 == codec::sha256(&value)
                            }
                            None => false,
                        };
                        if !same {
                            pinned_after.insert(key, Pinned::Inline(value));
                            changed_pins = true;
                        }
                    }
                }
            } else {
                match (&value, state.rows.get(&key)) {
                    (None, None) => {}
                    (Some(value), Some(stamp)) if stamp.matches(value) => {}
                    _ => row_changes.push((key, value)),
                }
            }
        }
        let rows_after_empty = {
            let removed: BTreeSet<&String> = row_changes
                .iter()
                .filter(|(_, value)| value.is_none())
                .map(|(key, _)| key)
                .collect();
            let added = row_changes.iter().any(|(_, value)| value.is_some());
            !added && state.rows.keys().all(|key| removed.contains(key))
        };
        let delete = rows_after_empty && pinned_after.is_empty();
        let checkpoint = full.is_some() && state.wants_full_image() && !delete;
        if !changed_pins && row_changes.is_empty() && !checkpoint {
            return Ok(None);
        }
        if delete && state.name.is_none() {
            // Nothing exists and nothing remains.
            return Ok(None);
        }
        let name = match &state.name {
            Some(name) => name.clone(),
            None => codec::scope_name(family.tag, &state.id.key, &self.incarnation())?,
        };
        let scope = ScopeRef::new(family.kind, name.clone());
        let previous = state.version;
        let next = next_version(previous)?;
        if delete {
            return Ok(Some(ScopePlan {
                index,
                family_tag: family.tag,
                key: state.id.key.clone(),
                old_window: state.window,
                old_since: state.since_checkpoint,
                scope,
                previous,
                next,
                delete: true,
                pinned_after: BTreeMap::new(),
                rows: Vec::new(),
                checkpoint: false,
                row_changes: Vec::new(),
                live_after: 0,
                new_chunks: Vec::new(),
                dead_chunks: state.chunk_refs(),
                spill: None,
            }));
        }
        let mut new_chunks = Vec::new();
        let mut dead_chunks = Vec::new();
        // Pinned values: large ones move to chunks; replaced chunks die.
        for pinned in pinned_after.values_mut() {
            if let Pinned::Inline(value) = pinned
                && value.len() > PINNED_INLINE_LIMIT
            {
                let pending = self.new_chunk(&name, value)?;
                *pinned = Pinned::Chunk(pending.chunk.clone());
                new_chunks.push(pending);
            }
        }
        for (key, old) in &state.pinned {
            if let Pinned::Chunk(chunk) = old {
                let kept =
                    matches!(pinned_after.get(key), Some(Pinned::Chunk(now)) if now == chunk);
                if !kept {
                    dead_chunks.push(chunk.clone());
                }
            }
        }
        // Keep the head bounded: move the largest inline pins to chunks.
        loop {
            let size = state.head(&pinned_after, state.window, 0, 0)?.len();
            if size <= HEAD_LIMIT {
                break;
            }
            let largest = pinned_after
                .iter()
                .filter_map(|(key, pinned)| match pinned {
                    Pinned::Inline(value) => Some((key.clone(), value.len())),
                    Pinned::Chunk(_) => None,
                })
                .max_by_key(|(_, len)| *len);
            let Some((key, _)) = largest else {
                return Err(SpiError::Misuse(format!(
                    "{} has a head of {size} bytes even with every pinned value chunked",
                    state.id
                )));
            };
            if let Some(Pinned::Inline(value)) = pinned_after.get(&key).cloned() {
                let pending = self.new_chunk(&name, &value)?;
                pinned_after.insert(key, Pinned::Chunk(pending.chunk.clone()));
                new_chunks.push(pending);
            }
        }
        // Row entries.
        let mut stamps_after: Vec<(String, Option<Stamp>)> = Vec::new();
        let mut ops: Vec<RowOp> = Vec::new();
        let mut live_after = state.live_bytes;
        let checkpoint_image: Option<BTreeMap<String, Arc<Vec<u8>>>> = if checkpoint {
            full.map(|image| {
                image
                    .into_iter()
                    .filter(|(key, _)| !family.is_pinned(key))
                    .collect()
            })
        } else {
            None
        };
        let stamp_for = |key: &str, value: &Arc<Vec<u8>>, chunk: Option<ChunkRef>| -> Stamp {
            let op_len = match &chunk {
                Some(chunk) => op_bytes(key, chunk.name.as_str().len() + 40),
                None => op_bytes(key, value.len()),
            };
            Stamp {
                digest: chunk
                    .as_ref()
                    .map_or_else(|| codec::sha256(value), |chunk| chunk.sha256),
                len: value.len() as u64,
                chunk,
                shared: (value.len() >= SHARED_STAMP_MIN).then(|| Arc::clone(value)),
                op_bytes: op_len,
            }
        };
        // A large value equal to a chunk this plan retires takes that chunk
        // over instead of uploading the bytes again: a boundary
        // promotion moves the provisional tail's body to the session entry
        // unchanged in one commit.
        let mut chunk_for = |value: &Arc<Vec<u8>>,
                             retiring: &mut HashMap<([u8; 32], u64), Vec<ChunkRef>>|
         -> Result<ChunkRef, SpiError> {
            let digest = codec::sha256(value);
            if let Some(chunk) = retiring
                .get_mut(&(digest, value.len() as u64))
                .and_then(Vec::pop)
            {
                return Ok(chunk);
            }
            let pending = self.new_chunk(&name, value)?;
            let chunk = pending.chunk.clone();
            new_chunks.push(pending);
            Ok(chunk)
        };
        let mut retiring: HashMap<([u8; 32], u64), Vec<ChunkRef>> = HashMap::new();
        if let Some(image) = checkpoint_image {
            // A checkpoint: RESET, then every live row entry. Unchanged
            // chunked values keep their chunk; every earlier spill dies.
            ops.push(RowOp::Reset);
            live_after = 0;
            let kept: HashMap<&String, ChunkRef> = image
                .iter()
                .filter_map(|(key, value)| {
                    state
                        .rows
                        .get(key)
                        .filter(|stamp| stamp.chunk.is_some() && stamp.matches(value))
                        .and_then(|stamp| stamp.chunk.clone())
                        .map(|chunk| (key, chunk))
                })
                .collect();
            let kept_names: HashSet<&str> =
                kept.values().map(|chunk| chunk.name.as_str()).collect();
            for stamp in state.rows.values() {
                if let Some(chunk) = &stamp.chunk
                    && !kept_names.contains(chunk.name.as_str())
                {
                    retiring
                        .entry((chunk.sha256, chunk.len))
                        .or_default()
                        .push(chunk.clone());
                }
            }
            for (key, value) in &image {
                let stamp = if let Some(chunk) = kept.get(key) {
                    ops.push(RowOp::PutChunk(key.clone(), chunk.clone()));
                    stamp_for(key, value, Some(chunk.clone()))
                } else if value.len() > INLINE_VALUE_LIMIT {
                    let chunk = chunk_for(value, &mut retiring)?;
                    ops.push(RowOp::PutChunk(key.clone(), chunk.clone()));
                    stamp_for(key, value, Some(chunk))
                } else {
                    ops.push(RowOp::Put(key.clone(), Arc::clone(value)));
                    stamp_for(key, value, None)
                };
                live_after += stamp.op_bytes;
                stamps_after.push((key.clone(), Some(stamp)));
            }
            dead_chunks.extend(state.row_chunks.iter().map(|(_, chunk)| chunk.clone()));
        } else {
            for (key, _) in &row_changes {
                if let Some(chunk) = state.rows.get(key).and_then(|stamp| stamp.chunk.as_ref()) {
                    retiring
                        .entry((chunk.sha256, chunk.len))
                        .or_default()
                        .push(chunk.clone());
                }
            }
            for (key, value) in row_changes {
                if let Some(old) = state.rows.get(&key) {
                    live_after = live_after.saturating_sub(old.op_bytes);
                }
                match value {
                    None => {
                        ops.push(RowOp::Delete(key.clone()));
                        stamps_after.push((key, None));
                    }
                    Some(value) => {
                        let stamp = if value.len() > INLINE_VALUE_LIMIT {
                            let chunk = chunk_for(&value, &mut retiring)?;
                            ops.push(RowOp::PutChunk(key.clone(), chunk.clone()));
                            stamp_for(&key, &value, Some(chunk))
                        } else {
                            ops.push(RowOp::Put(key.clone(), Arc::clone(&value)));
                            stamp_for(&key, &value, None)
                        };
                        live_after += stamp.op_bytes;
                        stamps_after.push((key, Some(stamp)));
                    }
                }
            }
        }
        dead_chunks.extend(retiring.into_values().flatten());
        let rows = codec::encode_rows(&ops)?;
        Ok(Some(ScopePlan {
            index,
            family_tag: family.tag,
            key: state.id.key.clone(),
            old_window: state.window,
            old_since: state.since_checkpoint,
            scope,
            previous,
            next,
            delete: false,
            pinned_after,
            rows,
            checkpoint,
            row_changes: stamps_after,
            live_after,
            new_chunks,
            dead_chunks,
            spill: None,
        }))
    }

    /// Keep the main batch within [`BATCH_BUDGET`]: spill the largest
    /// scopes' rows into chunks, each replaced by one spill row.
    fn fit_batch(&self, plans: &mut [ScopePlan]) -> Result<(), SpiError> {
        loop {
            let heads: usize = plans
                .iter()
                .filter(|plan| !plan.delete)
                .map(|plan| plan_head_of(plan).map_or(HEAD_LIMIT, |head| head.len()))
                .sum();
            let rows: usize = plans.iter().map(ScopePlan::row_bytes).sum();
            if heads + rows <= BATCH_BUDGET {
                return Ok(());
            }
            let Some(largest) = plans
                .iter_mut()
                .filter(|plan| plan.spill.is_none() && plan.row_bytes() > MAX_ROW_BYTES / 4)
                .max_by_key(|plan| plan.row_bytes())
            else {
                return Err(SpiError::TooLarge {
                    head_bytes: heads,
                    row_bytes: rows,
                    budget: BATCH_BUDGET,
                });
            };
            let packed = Arc::new(codec::pack_rows(&largest.rows));
            let owner = largest.scope.name.clone();
            let pending = self.new_chunk(&owner, &packed)?;
            let spill = pending.chunk.clone();
            largest.rows = codec::encode_rows(&[RowOp::Spill(spill.clone())])?;
            largest.new_chunks.push(pending);
            largest.spill = Some(spill);
        }
    }

    fn adopt(&self, state: &mut ScopeState, plan: ScopePlan) {
        // The scope's committed state changes here: a view published of the
        // earlier one is taken out before the scope's lock is let go, and
        // the adapter publishes the new one under the same lock.
        self.drop_committed_view(&state.id);
        if plan.delete {
            // The cell keeps its classification: only a usable scope
            // commits, and a delete leaves it usable.
            let id = state.id.clone();
            let classification = state.classification.clone();
            *state = ScopeState::empty(id);
            state.classification = classification;
            return;
        }
        let window = plan_window_of(&plan);
        state.name = Some(plan.scope.name.clone());
        state.version = Some(plan.next);
        state.pinned = plan.pinned_after;
        if plan.checkpoint {
            state.rows.clear();
            state.row_chunks.clear();
            state.since_checkpoint = plan.rows.iter().map(|row| row.len() as u64).sum();
            state.checkpoint_asked = false;
        } else {
            state.since_checkpoint += plan.rows.iter().map(|row| row.len() as u64).sum::<u64>();
        }
        for (key, stamp) in plan.row_changes {
            match stamp {
                Some(stamp) => {
                    state.rows.insert(key, stamp);
                }
                None => {
                    state.rows.remove(&key);
                }
            }
        }
        if let Some(spill) = plan.spill {
            state.row_chunks.push((window.e.saturating_sub(1), spill));
        }
        state.live_bytes = plan.live_after;
        state.window = window;
        state.body = Body::Loaded;
    }
}

/// The locked scopes of one adapter call that changes memory.
///
/// A call mutates memory first and commits to the host after; its future can
/// be dropped at any await in between (a cancelled task, an aborted drain).
/// Armed, this guard poisons every scope it holds when it is dropped, since
/// memory may then hold a change the host never got. The commit runs on a
/// task that owns the scopes ([`ArmedScopes::commit_detached`]), so a caller
/// dropped after the hand-off still lands its batch and adopts it, or
/// poisons, exactly as if it had waited. An adapter gate held with the
/// scopes ([`ArmedScopes::hold`]) stays held until the commit settles.
pub struct ArmedScopes {
    realm: Arc<SpiRealm>,
    guards: Vec<ScopeGuard>,
    armed: bool,
    gate: Option<tokio::sync::OwnedRwLockReadGuard<()>>,
}

impl std::fmt::Debug for ArmedScopes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArmedScopes")
            .field("scopes", &self.guards.len())
            .field("armed", &self.armed)
            .field("gate", &self.gate.is_some())
            .finish()
    }
}

impl ArmedScopes {
    /// Wrap locked scopes, disarmed.
    #[must_use]
    pub fn new(realm: Arc<SpiRealm>, guards: Vec<ScopeGuard>) -> Self {
        Self {
            realm,
            guards,
            armed: false,
            gate: None,
        }
    }

    /// Keep an adapter's gate held for as long as these scopes are, so a
    /// commit handed off by a dropped caller still runs under it.
    #[must_use]
    pub fn hold(mut self, gate: tokio::sync::OwnedRwLockReadGuard<()>) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Lock `ids` into these scopes, which hold none yet, for the store call
    /// `call` ([`SpiRealm::lock_scopes_for`]). An adapter that takes its gate
    /// first holds it here while it waits for the scopes, so a call dropped
    /// in that wait lets the gate go as a release does.
    pub(crate) async fn lock_for(&mut self, call: &'static str, ids: &[ScopeId]) {
        debug_assert!(self.guards.is_empty(), "these scopes are locked already");
        let realm = Arc::clone(&self.realm);
        self.guards = realm.lock_scopes_for(call, ids).await;
    }

    /// Lock the scope `id` into these scopes for the store call `call`
    /// ([`SpiRealm::lock_scopes_for`]), after the ones they hold: for an
    /// adapter that deals with each scope as soon as it has it, before it
    /// waits for the next. The caller asks for its scopes in [`ScopeId`]
    /// order, each once, which is what keeps two calls from waiting for
    /// each other. A call dropped in the wait lets go what it holds as a
    /// release does.
    pub(crate) async fn lock_next_for(&mut self, call: &'static str, id: &ScopeId) {
        debug_assert!(
            self.guards.last().is_none_or(|held| held.id() < id),
            "scopes are locked in their order, each once"
        );
        let realm = Arc::clone(&self.realm);
        let mut next = realm.lock_scopes_for(call, std::slice::from_ref(id)).await;
        self.guards.append(&mut next);
    }

    /// Take `guard` into these scopes, after the ones they hold: a scope
    /// its caller took by a try through the hand-over record, without
    /// waiting ([`Self::lock_next_for`] waits). From here on the scope is
    /// let go with the others, through the record.
    pub(crate) fn hold_scope(&mut self, guard: ScopeGuard) {
        debug_assert!(
            self.guards.last().is_none_or(|held| held.id() < guard.id()),
            "scopes are locked in their order, each once"
        );
        self.guards.push(guard);
    }

    /// From now on a drop poisons every held scope: call it right before the
    /// in-memory change starts.
    pub fn arm(&mut self) {
        self.armed = true;
    }

    /// The change settled (nothing changed, or its commit adopted or
    /// poisoned): a drop no longer poisons.
    pub fn disarm(&mut self) {
        self.armed = false;
    }

    #[must_use]
    pub fn guards(&self) -> &[ScopeGuard] {
        &self.guards
    }

    pub fn guards_mut(&mut self) -> &mut [ScopeGuard] {
        &mut self.guards
    }

    /// Commit `deltas` (each paired with the index of its scope in
    /// [`Self::guards`]) as one batch ([`SpiRealm::commit`], which poisons
    /// what a failed batch may have changed), then disarm.
    ///
    /// # Errors
    /// The commit's failure. A delta naming a scope these do not hold is
    /// [`SpiError::Misuse`] and leaves the scopes armed, so their drop
    /// poisons them all.
    pub async fn commit_in_place(
        &mut self,
        deltas: Vec<(usize, ScopeDelta)>,
    ) -> Result<(), SpiError> {
        let mut by_index: BTreeMap<usize, ScopeDelta> = deltas.into_iter().collect();
        let mut states: Vec<&mut ScopeState> = Vec::with_capacity(by_index.len());
        let mut ordered = Vec::with_capacity(by_index.len());
        for (index, guard) in self.guards.iter_mut().enumerate() {
            if let Some(delta) = by_index.remove(&index) {
                states.push(&mut **guard);
                ordered.push(delta);
            }
        }
        if !by_index.is_empty() {
            return Err(SpiError::Misuse(
                "a commit names a scope it does not hold".to_string(),
            ));
        }
        let outcome = self.realm.commit(&mut states, ordered).await;
        self.armed = false;
        outcome
    }

    /// [`Self::commit_in_place`] on a task that owns these scopes (and the
    /// held gate) until the commit settles; answers them back once it
    /// landed.
    ///
    /// # Errors
    /// The commit's failure; the scopes are released after the realm
    /// poisoned what the batch may have changed.
    pub async fn commit_detached(self, deltas: Vec<(usize, ScopeDelta)>) -> Result<Self, SpiError> {
        let task = tokio::spawn(async move {
            let mut scopes = self;
            let outcome = scopes.commit_in_place(deltas).await;
            (scopes, outcome)
        });
        match task.await {
            Ok((scopes, Ok(()))) => Ok(scopes),
            Ok((scopes, Err(error))) => {
                drop(scopes);
                Err(error)
            }
            // The task panicked or its runtime shut down: it dropped its
            // armed scopes, which poisoned them, and a batch it had handed
            // to the host stays remembered as unsettled.
            Err(error) => Err(SpiError::Misuse(format!(
                "the host commit task failed: {error}"
            ))),
        }
    }
}

const DROPPED_CALL: &str =
    "a call was dropped while it changed this scope; memory may hold a change the host never got";

/// The commit future borrows its scopes. They may outlive that future and
/// even the next acquire. Classify cancellation while the batch still
/// holds its fence, before the caller can release the scopes.
struct PendingCommit<'a, 'scope> {
    realm: &'a SpiRealm,
    scopes: &'a mut [&'scope mut ScopeState],
    changed: &'a [usize],
}

impl Drop for PendingCommit<'_, '_> {
    fn drop(&mut self) {
        for &index in self.changed {
            self.realm
                .poison_scope(self.scopes[index], ScopePoisonCause::Dropped, DROPPED_CALL);
        }
    }
}

impl Drop for ArmedScopes {
    fn drop(&mut self) {
        if self.armed {
            for guard in &mut self.guards {
                self.realm
                    .poison_scope(guard, ScopePoisonCause::Dropped, DROPPED_CALL);
            }
        }
        // Through the hand-over record: in place when no call is queued for
        // a scope or for the gate, on the release thread otherwise, the
        // scopes before the gate.
        self.realm
            .handoff
            .release(std::mem::take(&mut self.guards), self.gate.take());
    }
}

/// The scope's window after the plan: rows append at the old end; a
/// checkpoint drops every row before its first one.
fn plan_window_of(plan: &ScopePlan) -> WindowV1 {
    let old = plan.old_window;
    let appended = plan.rows.len() as u64;
    if plan.checkpoint {
        WindowV1 {
            s: old.e,
            e: old.e + appended,
        }
    } else {
        WindowV1 {
            s: old.s,
            e: old.e + appended,
        }
    }
}

fn plan_head_of(plan: &ScopePlan) -> Result<Vec<u8>, SpiError> {
    let window = plan_window_of(plan);
    let since = if plan.checkpoint {
        plan.rows.iter().map(|row| row.len() as u64).sum()
    } else {
        plan.old_since + plan.rows.iter().map(|row| row.len() as u64).sum::<u64>()
    };
    let pin = plan
        .pinned_after
        .iter()
        .map(|(key, value)| {
            let wire = match value {
                Pinned::Inline(bytes) => codec::pin_inline(bytes),
                Pinned::Chunk(chunk) => PinnedV1::Chunk(chunk.to_wire()),
            };
            (key.clone(), wire)
        })
        .collect();
    ScopeHeadV1 {
        f: FORMAT_V1,
        fam: plan.family_tag.to_string(),
        key: plan.key.clone(),
        pin,
        w: window,
        lb: plan.live_after,
        sb: since,
    }
    .encode()
}
