//! Tests of the host store harness, unrun until the validation candidate:
//! the reference store passes the host store chapter, stores that break an
//! obligation fail it at the row that names the obligation, and the long
//! run chapters accept a Core that resumes as the contract says and refuse
//! one that calls the model again for a committed round.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use meerkat_core::host_store::{
    AcquireMode, CommitBatch, CommitId, FenceGrant, FenceTiming, FenceToken, HeadPage, HostStore,
    HostStoreError, Row, RowIndex, ScopeConflict, ScopeHead, ScopeKind, ScopeName, ScopeRef,
    ScopeUpdate, ScopeVersion, VersionedHead,
};
use meerkat_core::{RunId, ToolCallDedupeKey};
use serde_json::value::RawValue;

use crate::long_run::{
    BeforeResume, DurableWorkerHarness, KillPoint, KilledRun, KilledWorker, LongRunHarness,
    LongRunPlan, OtherWriterOutcome, RestartReport, RestartedWorker, ResumeGate, ResumePointKind,
    ResumedRun, RoundSet, call_id, resumes, takes_first_commit,
};
use crate::{AcquireDrop, ConformanceFailure, HostStoreFactory, InMemoryHostStore, chapters};

/// A store that meets obligation 4 at load: the reference store refuses the
/// second batch for one version at commit, and this store keeps it instead,
/// so the scope loads as a typed conflict at that version from then on. With
/// `per_scope` its listings report such a scope in `conflicts`; without, a
/// page that would show it fails whole, as a store that does not report a
/// conflict per scope does. With `rows_serve`, a row read of such a scope
/// answers the rows of the batch the reference store kept instead of the
/// conflict, as a store that checks its versions at head loads only does.
struct LoadConflicting {
    inner: Arc<InMemoryHostStore>,
    per_scope: bool,
    rows_serve: bool,
    newest: AtomicU64,
    conflicted: Mutex<BTreeMap<ScopeRef, ScopeVersion>>,
}

impl LoadConflicting {
    fn factory(per_scope: bool) -> Shared {
        Self::canary(per_scope, false)
    }

    /// Lists its conflicts per scope and fails their head loads, but serves
    /// their rows.
    fn serving_rows() -> Shared {
        Self::canary(true, true)
    }

    fn canary(per_scope: bool, rows_serve: bool) -> Shared {
        let inner = Arc::new(InMemoryHostStore::new());
        let store = Arc::new(Self {
            inner: Arc::clone(&inner),
            per_scope,
            rows_serve,
            newest: AtomicU64::new(0),
            conflicted: Mutex::new(BTreeMap::new()),
        });
        Shared::canary(inner, store)
    }

    fn conflict_of(&self, scope: &ScopeRef) -> Option<HostStoreError> {
        self.conflicted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(scope)
            .map(|version| HostStoreError::Conflict {
                scope: scope.clone(),
                current: Some(*version),
            })
    }
}

#[async_trait]
impl HostStore for LoadConflicting {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        let grant = self.inner.acquire_fence(mode).await?;
        self.newest.fetch_max(grant.token.get(), Ordering::SeqCst);
        Ok(grant)
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        self.inner.renew_fence(token).await
    }

    fn fence_timing(&self) -> FenceTiming {
        self.inner.fence_timing()
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        match self.conflict_of(scope) {
            Some(conflict) => Err(conflict),
            None => self.inner.load_head(scope).await,
        }
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        let every = self.inner.list_heads(kind, after, usize::MAX).await?;
        let conflicted = self
            .conflicted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut heads = Vec::new();
        let mut conflicts = Vec::new();
        let mut last = None;
        let mut more = false;
        for entry in every.heads {
            if heads.len() + conflicts.len() == limit {
                more = true;
                break;
            }
            let scope = ScopeRef::new(kind, entry.name.clone());
            last = Some(entry.name.clone());
            match conflicted.get(&scope) {
                Some(version) if self.per_scope => {
                    conflicts.push(ScopeConflict::new(entry.name, *version, Vec::new()));
                }
                Some(version) => {
                    return Err(HostStoreError::Conflict {
                        scope,
                        current: Some(*version),
                    });
                }
                None => heads.push(entry),
            }
        }
        let next = if more { last } else { None };
        Ok(HeadPage::new(heads, next).with_conflicts(conflicts))
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        match self.conflict_of(scope) {
            Some(conflict) if !self.rows_serve => Err(conflict),
            _ => self.inner.read_rows(scope, from, limit).await,
        }
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        match self.inner.commit(batch).await {
            // A second batch for a version under the current token is kept:
            // its first scope loads as a typed conflict at that version.
            Err(HostStoreError::Conflict {
                scope,
                current: Some(version),
            }) if batch.fence().get() == self.newest.load(Ordering::SeqCst) => {
                self.conflicted
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(scope, version);
                Ok(())
            }
            answer => answer,
        }
    }
}

/// Hands out handles over one store: one realm that outlives its processes.
struct Shared {
    store: Arc<dyn HostStore>,
    memory: Arc<InMemoryHostStore>,
}

impl Shared {
    fn reference(memory: InMemoryHostStore) -> Self {
        let memory = Arc::new(memory);
        Self {
            store: Arc::clone(&memory) as Arc<dyn HostStore>,
            memory,
        }
    }

    fn canary(memory: Arc<InMemoryHostStore>, store: Arc<dyn HostStore>) -> Self {
        Self { store, memory }
    }
}

#[async_trait]
impl HostStoreFactory for Shared {
    async fn open(&self) -> Result<Arc<dyn HostStore>, ConformanceFailure> {
        Ok(Arc::clone(&self.store))
    }

    async fn lapse_fence_leases(&self) -> Result<(), ConformanceFailure> {
        self.memory.lapse_fence_leases();
        Ok(())
    }
}

/// Returns `Pending` once, waking itself, so a canary's commit stops between
/// two scopes the way a remote store's commit stops between two requests.
#[derive(Default)]
struct YieldOnce(bool);

impl Future for YieldOnce {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

/// The canary stores: each forwards to the reference store and breaks one
/// obligation in its commit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Breaks {
    /// Commits every batch under the newest token: no fencing.
    Fencing,
    /// Applies a batch one scope at a time, stopping between scopes: not
    /// all or nothing.
    Atomicity,
    /// Moves each scope from its current version, whatever the batch says:
    /// two batches for one version both land.
    VersionChain,
    /// Answers a takeover with the newest token granted before it: a grant
    /// no higher than an earlier one.
    TokenOrder,
    /// Takes a commit's place in the store's order when it is first polled,
    /// and applies the batch only when the commit completes, even after a
    /// higher acquire: a batch ordered before an acquire that a load right
    /// after the acquire does not show yet.
    LateVisibility,
    /// Skips the fence check at commit: a batch under a superseded token is
    /// acknowledged and never applied, as a store that fences only at load
    /// answers it.
    CommitFence,
}

struct Canary {
    inner: Arc<InMemoryHostStore>,
    breaks: Breaks,
    newest: AtomicU64,
}

impl Canary {
    fn factory(breaks: Breaks) -> Shared {
        let inner = Arc::new(InMemoryHostStore::new());
        let canary = Arc::new(Self {
            inner: Arc::clone(&inner),
            breaks,
            newest: AtomicU64::new(0),
        });
        Shared::canary(inner, canary)
    }
}

#[async_trait]
impl HostStore for Canary {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        let before = self.newest.load(Ordering::SeqCst);
        let grant = self.inner.acquire_fence(mode).await?;
        self.newest.fetch_max(grant.token.get(), Ordering::SeqCst);
        if self.breaks == Breaks::TokenOrder && mode == AcquireMode::Takeover && before > 0 {
            return Ok(FenceGrant {
                token: FenceToken::new(before),
                ..grant
            });
        }
        Ok(grant)
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        self.inner.renew_fence(token).await
    }

    fn fence_timing(&self) -> FenceTiming {
        self.inner.fence_timing()
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        self.inner.load_head(scope).await
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        self.inner.list_heads(kind, after, limit).await
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        self.inner.read_rows(scope, from, limit).await
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        match self.breaks {
            Breaks::Fencing => {
                let newest = FenceToken::new(self.newest.load(Ordering::SeqCst));
                let rebatched = CommitBatch::try_new(
                    batch.commit_id().clone(),
                    newest,
                    batch.updates().to_vec(),
                )?;
                self.inner.commit(&rebatched).await
            }
            Breaks::Atomicity => {
                for index in 0..batch.updates().len() {
                    if index > 0 {
                        YieldOnce::default().await;
                    }
                    self.inner.apply_one_update(batch, index)?;
                }
                Ok(())
            }
            Breaks::VersionChain => {
                let mut updates = Vec::with_capacity(batch.updates().len());
                for update in batch.updates() {
                    let current = self
                        .inner
                        .load_head(&update.scope)
                        .await?
                        .map(|head| head.version);
                    let next = current
                        .map_or(Some(ScopeVersion::FIRST), ScopeVersion::next)
                        .ok_or_else(|| HostStoreError::Invalid("version overflow".to_string()))?;
                    updates.push(ScopeUpdate {
                        previous: current,
                        next,
                        ..update.clone()
                    });
                }
                let rebatched =
                    CommitBatch::try_new(batch.commit_id().clone(), batch.fence(), updates)?;
                self.inner.commit(&rebatched).await
            }
            Breaks::TokenOrder => self.inner.commit(batch).await,
            Breaks::LateVisibility => {
                if self.inner.commit_point(batch)? {
                    return Ok(());
                }
                YieldOnce::default().await;
                self.inner.apply_unfenced(batch)
            }
            Breaks::CommitFence => {
                if batch.fence().get() < self.newest.load(Ordering::SeqCst) {
                    return Ok(());
                }
                self.inner.commit(batch).await
            }
        }
    }
}

/// A handle that serves each kind's listing from its first full listing of
/// that kind, forever, applying only its own commits to it: a listing kept
/// from one granted acquire for the next.
struct StaleRelist {
    inner: Arc<InMemoryHostStore>,
    listed: Mutex<BTreeMap<ScopeKind, BTreeMap<ScopeName, VersionedHead>>>,
}

impl StaleRelist {
    fn listed(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<ScopeKind, BTreeMap<ScopeName, VersionedHead>>> {
        self.listed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Hands out a new [`StaleRelist`] handle per open, over one store: each
/// process keeps its own listing.
struct StaleRelistFactory {
    memory: Arc<InMemoryHostStore>,
}

#[async_trait]
impl HostStoreFactory for StaleRelistFactory {
    async fn open(&self) -> Result<Arc<dyn HostStore>, ConformanceFailure> {
        Ok(Arc::new(StaleRelist {
            inner: Arc::clone(&self.memory),
            listed: Mutex::new(BTreeMap::new()),
        }))
    }

    async fn lapse_fence_leases(&self) -> Result<(), ConformanceFailure> {
        self.memory.lapse_fence_leases();
        Ok(())
    }
}

#[async_trait]
impl HostStore for StaleRelist {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        self.inner.acquire_fence(mode).await
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        self.inner.renew_fence(token).await
    }

    fn fence_timing(&self) -> FenceTiming {
        self.inner.fence_timing()
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        self.inner.load_head(scope).await
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        let cached = self.listed().get(&kind).cloned();
        let heads = match cached {
            Some(heads) => heads,
            None => {
                let page = self.inner.list_heads(kind, None, usize::MAX).await?;
                let heads: BTreeMap<ScopeName, VersionedHead> = page
                    .heads
                    .into_iter()
                    .map(|entry| (entry.name, entry.head))
                    .collect();
                self.listed().insert(kind, heads.clone());
                heads
            }
        };
        let mut matching = heads
            .into_iter()
            .filter(|(name, _)| after.is_none_or(|after| name > after));
        let page: Vec<ScopeHead> = matching
            .by_ref()
            .take(limit)
            .map(|(name, head)| ScopeHead { name, head })
            .collect();
        let next = if matching.next().is_some() {
            page.last().map(|last| last.name.clone())
        } else {
            None
        };
        Ok(HeadPage::new(page, next))
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        self.inner.read_rows(scope, from, limit).await
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        self.inner.commit(batch).await?;
        let mut listed = self.listed();
        for update in batch.updates() {
            let Some(heads) = listed.get_mut(&update.scope.kind) else {
                continue;
            };
            if update.delete {
                heads.remove(&update.scope.name);
                continue;
            }
            let head = match &update.head {
                Some(head) => head.clone(),
                None => heads
                    .get(&update.scope.name)
                    .map(|known| known.head.clone())
                    .unwrap_or_default(),
            };
            heads.insert(
                update.scope.name.clone(),
                VersionedHead {
                    version: update.next,
                    commit_id: batch.commit_id().clone(),
                    head,
                },
            );
        }
        Ok(())
    }
}

/// More yields than any row polls a call before it drops it: a handle that
/// stops this often is still in its call when a row cuts it.
const STOPS: usize = 16;

/// Stops at `stops` yields, as a call that waits on a request does.
async fn stop(stops: usize) {
    for _ in 0..stops {
        YieldOnce::default().await;
    }
}

/// What an acquire its caller dropped part way left at the store.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Leaves {
    /// Nothing: the call stopped before the store decided anything.
    Nothing,
    /// Nothing when the call is dropped. The store then grants the dropped
    /// call once every lease has lapsed again, as a store does that completes
    /// a request its caller dropped, however late.
    NothingGrantedAtTheNextLapse,
    /// A mark above the current token and no grant: the handle has decided
    /// that its acquire goes on, and the store has granted nothing.
    Mark,
    /// The same when the call is dropped. The store then grants the dropped
    /// call before the next process's acquire reads the fence, as a store
    /// does that completes a request its caller dropped.
    MarkGrantedLater,
    /// The grant: the store granted the call, and the call stopped before
    /// its answer reached the caller.
    Grant,
}

impl Leaves {
    /// Whether the dropped call left a mark and no grant.
    const fn is_mark(self) -> bool {
        matches!(self, Self::Mark | Self::MarkGrantedLater)
    }
}

/// What a handle keeps of an acquire its caller dropped, and answers a later
/// call from instead of asking the store again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Keeps {
    /// Nothing but its mark, where it left one: a later call reads the fence
    /// again and applies its own mode to it.
    Nothing,
    /// The grant the store gave the dropped call: the handle's next call
    /// answers it as it was.
    Grant,
    /// That the acquire may go on (no live holder stood in its way): the
    /// handle's next call goes on to the grant, whatever mode it is in.
    Decision,
    /// The holder's remaining lease as the dropped call read it: a later
    /// call's grant carries that reading.
    Lease,
    /// Its mark as a token: a later call that the store answers `Held`
    /// names, as the holder, the token above the one the store named, which
    /// nobody was granted.
    MarkAsHolder,
}

/// A commit or a renew of the token an unfinished acquire stands above.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Call {
    Commit,
    Renew,
}

/// What a handle answers a commit or a renew of the token its unfinished
/// acquire stands above.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OldToken {
    /// What the store answers.
    AsTheStore,
    /// `Unavailable` while no higher token is granted, and what the store
    /// answers once one is.
    UnavailableUntilGranted,
    /// The same, with the renew written before it is refused: its caller is
    /// given no lease, and other processes count the lease it wrote.
    UnavailableAfterRecording,
    /// `Unavailable` for as long as the handle keeps anything of the
    /// acquire, a grant included.
    UnavailableWhileKept,
    /// `FencedOut` naming the token the acquire would be granted, while no
    /// higher token is granted.
    NamesAnUngrantedToken,
    /// The same for a commit only: a renew is left to the store, which
    /// serves it.
    NamesAnUngrantedTokenAtCommit,
    /// `FencedOut` naming a token nobody was granted, while no higher token
    /// is granted: a renew names a lower one than the commit before it.
    NamesALowerTokenAtRenew,
    /// `FencedOut` naming the refused token itself, while no higher token is
    /// granted.
    NamesTheRefusedToken,
}

/// How a [`SteppedAcquire`] handle's acquire goes, and what the handle does
/// once a caller dropped one.
#[derive(Clone, Copy, Debug)]
struct Shape {
    leaves: Leaves,
    keeps: Keeps,
    old_token: OldToken,
    /// Whether the acquire waits once before it reads the fence, as an
    /// acquire behind a network does: a drop at that wait finds that the
    /// call has read nothing, left nothing and kept nothing.
    waits_before_its_read: bool,
    /// Whether the acquire's waits are seconds of the runtime's clock, not
    /// yields: one second before its read, one before the store's grant and
    /// one after it.
    by_the_clock: bool,
    /// What the handle answers an exclusive acquire once the chapter has let
    /// every lease lapse five times (the fifth is the lapse before the
    /// row's second pass).
    after_five_lapses: AfterFiveLapses,
    /// Whether the handle's acquire never stops, as the reference store's
    /// own: it answers at its first poll, so no row can drop it part way.
    answers_at_once: bool,
    /// Whether the handle remembers the holder its last exclusive acquire
    /// was told, and answers a renew of a lower token `FencedOut` naming
    /// that holder without asking the store again.
    answers_from_the_holder_it_was_told: bool,
    /// When the handle voids the grant the store gave an acquire of its
    /// own that its caller dropped.
    voids: Voids,
    /// What the handle answers below a grant it voided.
    after_a_void: AfterAVoid,
    /// Whether the handle serves a commit or a renew only for a token one
    /// of its own acquires returned. A superseded token it leaves to the
    /// store, which names the current one.
    serves_only_its_own_tokens: bool,
    /// Whether the handle refuses a commit under any token none of its own
    /// acquires returned as `Invalid`, a superseded token included.
    refuses_every_commit_of_another_handles_token: bool,
    /// Whether the handle's exclusive acquire, held by exactly the grant an
    /// earlier call on this handle was not returned, voids that grant by
    /// granting the next number over it, and carries what remained of its
    /// lease.
    grants_over_its_own_unreturned_grant: bool,
    /// Whether the handle, once it granted over its own unreturned grant,
    /// answers a renew of the token below it `FencedOut` naming the voided
    /// grant, not the new one.
    names_the_voided_grant_at_the_renew: bool,
    /// Whether the handle's exclusive acquire, from the fifth lapse on,
    /// grants over every second live grant it meets, carrying what remained
    /// of its lease, and answers the others as the store does.
    grants_over_every_second_live_grant: bool,
    /// A batch the handle lands though the store refuses it.
    lands: Lands,
    /// Whether the store grants a token nobody asked for, by a takeover,
    /// right before the handle's first exclusive acquire after the store
    /// granted an acquire of its own that was dropped.
    meets_a_foreign_grant: bool,
}

/// A batch a [`SteppedAcquire`] handle lands though the store refuses it
/// `FencedOut`: the handle commits it under the current token.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lands {
    /// None: the store's refusal stands.
    Nothing,
    /// A batch of the token a dropped acquire's grant stands above, when
    /// it is sent again after it was refused.
    TheSameBatchAgain,
    /// A batch that carries the grant of a dropped acquire, which no call
    /// was returned.
    ABatchUnderTheDroppedGrant,
}

/// When a [`SteppedAcquire`] handle voids the grant the store gave an
/// acquire of its own that its caller dropped: nobody holds that grant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Voids {
    /// Never: the grant stands until its lease lapses.
    Never,
    /// When the call is dropped: before any other call is answered.
    AtTheDrop,
    /// After a commit of the lower token was answered: the commit may have
    /// named the grant, and the renew after it finds the grant voided.
    AfterTheCommit,
    /// First thing in the handle's next acquire: every answer before it
    /// may have named the grant.
    AtItsNextAcquire,
}

/// What a [`SteppedAcquire`] handle answers below a grant it voided.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AfterAVoid {
    /// The lower token stays refused, `Unavailable` while no token above it
    /// is granted, and the next grant is above the voided number.
    KeepsTheFence,
    /// A renew of the lower token succeeds again.
    ServesTheLowerToken,
    /// The next grant answers the voided number again.
    GrantsTheNumberAgain,
}

/// The call of a [`SteppedAcquire`] handle before which a void may fall.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum At {
    Commit,
    Renew,
    Acquire,
}

/// What a [`SteppedAcquire`] handle answers a fresh exclusive acquire once
/// the chapter has let every lease lapse five times.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AfterFiveLapses {
    /// What the store answers.
    AsTheStore,
    /// `Held`, naming a token nobody was granted, where it finds no live
    /// lease.
    InventsAHolder,
    /// `Held` by the live holder the store names, with no lease left.
    NamesNoLeaseLeft,
    /// The store's grant where no lease is live, carrying a superseded
    /// lease all the same.
    GrantsWithALease,
    /// The same at every fresh exclusive acquire from the fifth lapse on.
    GrantsWithALeaseEveryTime,
    /// Where no lease is live, a grant the store never made: the number
    /// above the highest token, carrying a superseded lease. The highest
    /// token is still the current one.
    NamesAGrantItNeverMade,
    /// Where no lease is live, the highest token itself as a grant,
    /// carrying a superseded lease.
    NamesTheHighestTokenAgain,
    /// The store's grant where no lease is live, carrying twice the lease
    /// the store declared.
    GrantsWithTwiceTheLease,
}

impl Shape {
    /// A handle that keeps nothing to answer from and leaves the old
    /// token's answers to the store.
    const fn leaving(leaves: Leaves) -> Self {
        Self {
            leaves,
            keeps: Keeps::Nothing,
            old_token: OldToken::AsTheStore,
            waits_before_its_read: false,
            by_the_clock: false,
            after_five_lapses: AfterFiveLapses::AsTheStore,
            answers_at_once: false,
            answers_from_the_holder_it_was_told: false,
            voids: Voids::Never,
            after_a_void: AfterAVoid::KeepsTheFence,
            serves_only_its_own_tokens: false,
            refuses_every_commit_of_another_handles_token: false,
            grants_over_its_own_unreturned_grant: false,
            names_the_voided_grant_at_the_renew: false,
            grants_over_every_second_live_grant: false,
            lands: Lands::Nothing,
            meets_a_foreign_grant: false,
        }
    }

    const fn keeping(self, keeps: Keeps) -> Self {
        Self { keeps, ..self }
    }

    const fn answering(self, old_token: OldToken) -> Self {
        Self { old_token, ..self }
    }

    const fn waiting_before_its_read(self) -> Self {
        Self {
            waits_before_its_read: true,
            ..self
        }
    }

    const fn by_the_clock(self) -> Self {
        Self {
            waits_before_its_read: true,
            by_the_clock: true,
            ..self
        }
    }

    const fn after_five_lapses(self, after_five_lapses: AfterFiveLapses) -> Self {
        Self {
            after_five_lapses,
            ..self
        }
    }

    const fn answering_at_once(self) -> Self {
        Self {
            answers_at_once: true,
            ..self
        }
    }

    const fn answering_from_the_holder_it_was_told(self) -> Self {
        Self {
            answers_from_the_holder_it_was_told: true,
            ..self
        }
    }

    const fn voiding(self, voids: Voids) -> Self {
        Self { voids, ..self }
    }

    const fn after_a_void(self, after_a_void: AfterAVoid) -> Self {
        Self {
            after_a_void,
            ..self
        }
    }

    const fn serving_only_its_own_tokens(self) -> Self {
        Self {
            serves_only_its_own_tokens: true,
            ..self
        }
    }

    const fn refusing_every_commit_of_another_handles_token(self) -> Self {
        Self {
            refuses_every_commit_of_another_handles_token: true,
            ..self
        }
    }

    const fn granting_over_its_own_unreturned_grant(self) -> Self {
        Self {
            grants_over_its_own_unreturned_grant: true,
            ..self
        }
    }

    const fn naming_the_voided_grant_at_the_renew(self) -> Self {
        Self {
            names_the_voided_grant_at_the_renew: true,
            ..self
        }
    }

    const fn granting_over_every_second_live_grant(self) -> Self {
        Self {
            grants_over_every_second_live_grant: true,
            ..self
        }
    }

    const fn landing(self, lands: Lands) -> Self {
        Self { lands, ..self }
    }

    const fn meeting_a_foreign_grant(self) -> Self {
        Self {
            meets_a_foreign_grant: true,
            ..self
        }
    }
}

/// What a [`SteppedAcquire`] realm saw.
#[derive(Default)]
struct Seen {
    /// Acquires dropped in flight before they read the fence.
    dropped_before_read: AtomicU64,
    /// Acquires dropped in flight after their read and before the store
    /// granted them.
    dropped_before_grant: AtomicU64,
    /// Acquires dropped in flight after the store granted them.
    dropped_after_grant: AtomicU64,
    /// Commits and renews of a token below an unfinished acquire that a
    /// handle answered `Unavailable`.
    unavailable: AtomicU64,
    /// Commits and renews of a token below an unfinished acquire that a
    /// handle answered `FencedOut` naming a token nobody was granted.
    named_ungranted: AtomicU64,
    /// Renews a handle answered `Unavailable` after it recorded them.
    recorded_refused: AtomicU64,
    /// Dropped acquires the store was asked to grant afterwards.
    late_grants_tried: AtomicU64,
    /// Dropped acquires the store granted afterwards.
    granted_late: AtomicU64,
    /// How often the chapter let every lease lapse.
    lapses: AtomicU64,
    /// The grants a handle voided, the newest last.
    voided: Mutex<Vec<FenceToken>>,
    /// The token the store granted a dropped acquire afterwards, until
    /// the handle that dropped it voids it.
    late_grant: Mutex<Option<FenceToken>>,
    /// The grants the store gave acquires that have not answered: those of
    /// dropped acquires stay.
    unanswered: Mutex<Vec<FenceToken>>,
    /// Tokens the store granted that nobody asked for, after the chapter
    /// dropped an acquire.
    foreign_grants: AtomicU64,
}

impl Seen {
    /// What the dropped acquire's holder was answered for its own token:
    /// the branch the row took.
    fn old_token_answer(&self) -> &'static str {
        if self.named_ungranted.load(Ordering::SeqCst) > 0 {
            "fenced out naming no grant"
        } else if self.recorded_refused.load(Ordering::SeqCst) > 0 {
            "unavailable, a lease recorded"
        } else if self.unavailable.load(Ordering::SeqCst) > 0 {
            "unavailable"
        } else if self.dropped_after_grant.load(Ordering::SeqCst) > 0 {
            "fenced out"
        } else {
            "ok"
        }
    }
}

/// Counts a call dropped here, unless the call got past.
struct Dropped<'a> {
    count: &'a AtomicU64,
    counts: bool,
}

impl<'a> Dropped<'a> {
    fn here(count: &'a AtomicU64) -> Self {
        Self {
            count,
            counts: true,
        }
    }

    fn passed(mut self) {
        self.counts = false;
    }
}

impl Drop for Dropped<'_> {
    fn drop(&mut self) {
        if self.counts {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// What a handle holds of an acquire that has not answered.
#[derive(Clone, Copy)]
struct Unfinished {
    /// The token the acquire stands above: the highest when it read the
    /// fence.
    above: FenceToken,
    /// What remained of that token's lease when it read the fence.
    lease: Duration,
    /// The grant the store gave it.
    grant: Option<FenceGrant>,
}

/// A handle over the reference store whose acquire takes its steps one at a
/// time, as a remote store's acquire does, so that a row can drop it part
/// way. The reference store's own acquire never stops. A call that is not
/// dropped answers what the reference store answers.
struct SteppedAcquire {
    inner: Arc<InMemoryHostStore>,
    shape: Shape,
    seen: Arc<Seen>,
    unfinished: Mutex<Option<Unfinished>>,
    /// The holder the handle's last exclusive acquire was told in a
    /// `Held` answer.
    told: Mutex<Option<FenceToken>>,
    /// The tokens this handle's own acquires returned.
    returned: Mutex<BTreeSet<FenceToken>>,
    /// The grant the store gave an acquire of this handle that has not
    /// answered: owed a void if the call is dropped.
    owes: Mutex<Option<FenceToken>>,
    /// The commits this handle answered `FencedOut`.
    fenced_out: Mutex<BTreeSet<CommitId>>,
    /// Acquires on this handle whose caller dropped them before they
    /// answered: the handle knows it sent a request nobody was returned.
    unreturned: AtomicU64,
    /// The grant this handle voided by granting over it in an acquire.
    voided_here: Mutex<Option<FenceToken>>,
    /// Live grants this handle's exclusive acquires met from the fifth
    /// lapse on.
    live_grants_met: AtomicU64,
}

impl SteppedAcquire {
    fn unfinished(&self) -> std::sync::MutexGuard<'_, Option<Unfinished>> {
        self.unfinished
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The acquire's one wait before it reads the fence: one wake, or one
    /// second of the runtime's clock.
    async fn wait_before_the_read(&self) {
        if self.shape.by_the_clock {
            tokio::time::sleep(Duration::from_secs(1)).await;
        } else {
            YieldOnce::default().await;
        }
    }

    /// One of the acquire's waits after its read: more wakes than a row
    /// polls a call for, or one second of the runtime's clock.
    async fn wait(&self) {
        if self.shape.by_the_clock {
            tokio::time::sleep(Duration::from_secs(1)).await;
        } else {
            stop(STOPS).await;
        }
    }

    /// The handle's own answer to a commit or a renew of `token`, where its
    /// unfinished acquire stands above that token and its shape does not
    /// leave the answer to the store.
    fn old_token_answer(&self, token: FenceToken, call: Call) -> Option<HostStoreError> {
        let unfinished = (*self.unfinished())?;
        if token != unfinished.above {
            return None;
        }
        let ungranted = self.inner.fence().0 == unfinished.above;
        let unavailable = || {
            HostStoreError::Unavailable(format!(
                "an acquire above token {token} is not granted yet"
            ))
        };
        // A token above the holder's that nobody was granted.
        let fenced_out = |above: u64| HostStoreError::FencedOut {
            current: FenceToken::new(token.get() + above),
        };
        let answer = match (self.shape.old_token, call) {
            (OldToken::AsTheStore, _) | (OldToken::NamesAnUngrantedTokenAtCommit, Call::Renew) => {
                None
            }
            (OldToken::UnavailableUntilGranted | OldToken::UnavailableAfterRecording, _) => {
                ungranted.then(unavailable)
            }
            (OldToken::UnavailableWhileKept, _) => Some(unavailable()),
            (OldToken::NamesAnUngrantedToken, _)
            | (OldToken::NamesAnUngrantedTokenAtCommit, Call::Commit)
            | (OldToken::NamesALowerTokenAtRenew, Call::Renew) => ungranted.then(|| fenced_out(1)),
            (OldToken::NamesALowerTokenAtRenew, Call::Commit) => ungranted.then(|| fenced_out(2)),
            (OldToken::NamesTheRefusedToken, _) => ungranted.then(|| fenced_out(0)),
        };
        if matches!(answer, Some(HostStoreError::Unavailable(_))) {
            self.seen.unavailable.fetch_add(1, Ordering::SeqCst);
        }
        if matches!(answer, Some(HostStoreError::FencedOut { .. })) {
            self.seen.named_ungranted.fetch_add(1, Ordering::SeqCst);
        }
        answer
    }
}

/// Hands out a new [`SteppedAcquire`] handle per open, over one store: what
/// a handle holds of a dropped acquire is its own.
struct SteppedAcquireFactory {
    memory: Arc<InMemoryHostStore>,
    shape: Shape,
    seen: Arc<Seen>,
    /// The further points at which the factory asks the chapter to drop an
    /// acquire.
    drops: Vec<AcquireDrop>,
    /// The lapse, counted from the chapter's first, right after which the
    /// store grants a token nobody asked for.
    grants_at_lapse: Option<u64>,
    /// The lapse from which the store grants a token nobody asked for
    /// right after every lapse.
    grants_from_lapse: Option<u64>,
    /// Whether the store grants a token nobody asked for, by a takeover,
    /// when the next process opens after the chapter dropped an acquire.
    grants_at_the_next_open: bool,
    /// What the dropped-acquire row said of the answers it took.
    notes: Mutex<Vec<String>>,
}

impl SteppedAcquireFactory {
    fn new(shape: Shape) -> Self {
        Self {
            memory: Arc::new(InMemoryHostStore::new()),
            shape,
            seen: Arc::new(Seen::default()),
            drops: Vec::new(),
            grants_at_lapse: None,
            grants_from_lapse: None,
            grants_at_the_next_open: false,
            notes: Mutex::new(Vec::new()),
        }
    }

    /// The factory also names `drops` as further drop points.
    fn dropping_at(self, drops: &[AcquireDrop]) -> Self {
        Self {
            drops: drops.to_vec(),
            ..self
        }
    }

    /// The store grants a token nobody asked for right after lapse `lapse`.
    fn granting_at_lapse(self, lapse: u64) -> Self {
        Self {
            grants_at_lapse: Some(lapse),
            ..self
        }
    }

    /// The store grants a token nobody asked for right after every lapse
    /// from lapse `lapse` on.
    fn granting_from_lapse(self, lapse: u64) -> Self {
        Self {
            grants_from_lapse: Some(lapse),
            ..self
        }
    }

    /// The store grants a token nobody asked for when the next process
    /// opens after the chapter dropped an acquire.
    fn granting_at_the_next_open(self) -> Self {
        Self {
            grants_at_the_next_open: true,
            ..self
        }
    }

    /// The row's lines whose text starts with `prefix`, in order.
    fn notes_of(&self, prefix: &str) -> Vec<String> {
        self.notes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|line| line.starts_with(prefix))
            .cloned()
            .collect()
    }

    /// The store completes the request its caller dropped: the dropped
    /// acquire is granted, and nobody holds its answer. Once per dropped
    /// acquire, counted in `dropped`.
    async fn grant_a_dropped_acquire(&self, dropped: u64) {
        if self.seen.late_grants_tried.swap(dropped, Ordering::SeqCst) < dropped
            && let Ok(grant) = self.memory.acquire_fence(AcquireMode::Exclusive).await
        {
            self.seen.granted_late.fetch_add(1, Ordering::SeqCst);
            *self
                .seen
                .late_grant
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(grant.token);
        }
    }
}

#[async_trait]
impl HostStoreFactory for SteppedAcquireFactory {
    async fn open(&self) -> Result<Arc<dyn HostStore>, ConformanceFailure> {
        if self.shape.leaves == Leaves::MarkGrantedLater {
            self.grant_a_dropped_acquire(self.seen.dropped_before_grant.load(Ordering::SeqCst))
                .await;
        }
        let dropped = self.seen.dropped_before_read.load(Ordering::SeqCst)
            + self.seen.dropped_before_grant.load(Ordering::SeqCst)
            + self.seen.dropped_after_grant.load(Ordering::SeqCst);
        if self.grants_at_the_next_open
            && dropped > 0
            && self.seen.foreign_grants.fetch_add(1, Ordering::SeqCst) == 0
        {
            // A token nobody asked for, granted over the live holder.
            self.memory
                .acquire_fence(AcquireMode::Takeover)
                .await
                .expect("the store grants a takeover");
        }
        Ok(Arc::new(SteppedAcquire {
            inner: Arc::clone(&self.memory),
            shape: self.shape,
            seen: Arc::clone(&self.seen),
            unfinished: Mutex::new(None),
            told: Mutex::new(None),
            returned: Mutex::new(BTreeSet::new()),
            owes: Mutex::new(None),
            fenced_out: Mutex::new(BTreeSet::new()),
            unreturned: AtomicU64::new(0),
            voided_here: Mutex::new(None),
            live_grants_met: AtomicU64::new(0),
        }))
    }

    async fn lapse_fence_leases(&self) -> Result<(), ConformanceFailure> {
        let lapse = self.seen.lapses.fetch_add(1, Ordering::SeqCst) + 1;
        self.memory.lapse_fence_leases();
        if self.shape.leaves == Leaves::NothingGrantedAtTheNextLapse {
            self.grant_a_dropped_acquire(self.seen.dropped_before_read.load(Ordering::SeqCst))
                .await;
        }
        if self.grants_at_lapse == Some(lapse)
            || self.grants_from_lapse.is_some_and(|from| lapse >= from)
        {
            // A token nobody asked for: no acquire of the chapter is in
            // flight or was dropped.
            self.memory
                .acquire_fence(AcquireMode::Exclusive)
                .await
                .expect("the store grants while no lease is live");
        }
        Ok(())
    }

    fn further_acquire_drops(&self) -> Vec<AcquireDrop> {
        self.drops.clone()
    }

    fn row_note(&self, row: &'static str, line: &str) {
        assert_eq!(row, "an_acquire_dropped_part_way");
        self.notes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(line.to_string());
    }
}

impl SteppedAcquire {
    /// The handle's acquire, one step at a time.
    async fn stepped_acquire(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        let kept = *self.unfinished();
        if let Some(kept) = kept {
            // A call after a dropped one: what the handle kept decides.
            match (self.shape.keeps, kept.grant) {
                // The grant the dropped call was given, answered as it was
                // without asking the store.
                (Keeps::Grant, Some(grant)) => {
                    *self.unfinished() = None;
                    return Ok(grant);
                }
                // On to the grant without reading the fence again, whatever
                // mode this call is in, with the lease the dropped call read.
                (Keeps::Decision, _) => {
                    *self.unfinished() = None;
                    let grant = self.inner.acquire_fence(AcquireMode::Takeover).await?;
                    return Ok(FenceGrant {
                        superseded_lease: kept.lease,
                        ..grant
                    });
                }
                // The fence read in this call and the call's own mode
                // applied to it, but the lease the dropped call read.
                (Keeps::Lease, _) => {
                    let (_, live) = self.inner.fence();
                    if mode == AcquireMode::Exclusive && !live.is_zero() {
                        return self.inner.acquire_fence(AcquireMode::Exclusive).await;
                    }
                    *self.unfinished() = None;
                    let grant = self.inner.acquire_fence(AcquireMode::Takeover).await?;
                    return Ok(FenceGrant {
                        superseded_lease: kept.lease,
                        ..grant
                    });
                }
                // The fence read in this call and the call's own mode, but
                // where the store answers `Held`, the handle names the
                // token above the holder's, its own mark's, as the holder.
                (Keeps::MarkAsHolder, _) => {
                    *self.unfinished() = None;
                    return match self.inner.acquire_fence(mode).await {
                        Err(HostStoreError::Held { holder, remaining }) => {
                            Err(HostStoreError::Held {
                                holder: FenceToken::new(holder.get() + 1),
                                remaining,
                            })
                        }
                        answer => answer,
                    };
                }
                // Only a mark is kept: the call goes on in its own mode on
                // what the store shows now.
                (Keeps::Nothing | Keeps::Grant, _) => {
                    *self.unfinished() = None;
                    return self.inner.acquire_fence(mode).await;
                }
            }
        }

        // A fresh call. Behind a network it waits before it has read
        // anything: a call dropped there left nothing and kept nothing.
        if self.shape.waits_before_its_read {
            let dropped = Dropped::here(&self.seen.dropped_before_read);
            self.wait_before_the_read().await;
            dropped.passed();
        }
        // It reads the fence and applies its mode to it.
        let (above, lease) = self.inner.fence();
        let lapses = self.seen.lapses.load(Ordering::SeqCst);
        let every_time = self.shape.after_five_lapses == AfterFiveLapses::GrantsWithALeaseEveryTime;
        let after_five_lapses =
            if mode == AcquireMode::Exclusive && (lapses == 5 || (every_time && lapses > 5)) {
                self.shape.after_five_lapses
            } else {
                AfterFiveLapses::AsTheStore
            };
        if mode == AcquireMode::Exclusive && !lease.is_zero() {
            let answer = self.inner.acquire_fence(AcquireMode::Exclusive).await;
            return match (after_five_lapses, answer) {
                // The live holder the store names, with no lease left.
                (AfterFiveLapses::NamesNoLeaseLeft, Err(HostStoreError::Held { holder, .. })) => {
                    Err(HostStoreError::Held {
                        holder,
                        remaining: Duration::ZERO,
                    })
                }
                (_, answer) => answer,
            };
        }
        match after_five_lapses {
            // No lease is live, and the handle names a holder all the same:
            // the token above the highest, which nobody was granted.
            AfterFiveLapses::InventsAHolder => {
                return Err(HostStoreError::Held {
                    holder: FenceToken::new(above.get() + 1),
                    remaining: self.inner.fence_timing().lease(),
                });
            }
            // No lease is live, and the grant carries one all the same.
            AfterFiveLapses::GrantsWithALease | AfterFiveLapses::GrantsWithALeaseEveryTime => {
                let grant = self.inner.acquire_fence(mode).await?;
                return Ok(FenceGrant {
                    superseded_lease: self.inner.fence_timing().lease(),
                    ..grant
                });
            }
            // No lease is live, and the handle answers a grant the store
            // never made.
            AfterFiveLapses::NamesAGrantItNeverMade => {
                return Ok(FenceGrant {
                    token: FenceToken::new(above.get() + 1),
                    superseded_lease: self.inner.fence_timing().lease(),
                });
            }
            // No lease is live, and the handle answers the highest token
            // once more.
            AfterFiveLapses::NamesTheHighestTokenAgain => {
                return Ok(FenceGrant {
                    token: above,
                    superseded_lease: self.inner.fence_timing().lease(),
                });
            }
            // No lease is live, and the grant carries more than any lease
            // the store records.
            AfterFiveLapses::GrantsWithTwiceTheLease => {
                let grant = self.inner.acquire_fence(mode).await?;
                return Ok(FenceGrant {
                    superseded_lease: self.inner.fence_timing().lease() * 2,
                    ..grant
                });
            }
            AfterFiveLapses::AsTheStore | AfterFiveLapses::NamesNoLeaseLeft => {}
        }
        if self.shape.answers_at_once {
            return self.inner.acquire_fence(mode).await;
        }
        if self.shape.leaves.is_mark() || self.shape.keeps != Keeps::Nothing {
            *self.unfinished() = Some(Unfinished {
                above,
                lease,
                grant: None,
            });
        }
        if self.shape.leaves != Leaves::Grant {
            // The call stops before the store has granted it.
            let dropped = Dropped::here(&self.seen.dropped_before_grant);
            self.wait().await;
            dropped.passed();
        }
        let answer = self.inner.acquire_fence(mode).await;
        if let (Leaves::Grant, Ok(grant)) = (self.shape.leaves, &answer) {
            if self.shape.keeps == Keeps::Grant
                && let Some(unfinished) = self.unfinished().as_mut()
            {
                unfinished.grant = Some(*grant);
            }
            // The store granted the call, and the call stops before its
            // answer reaches the caller. Until the call answers, the
            // handle knows of a grant nobody was returned: one that it
            // owes a void, where its shape voids such a grant.
            *self.owes() = Some(grant.token);
            self.unanswered().push(grant.token);
            let dropped = Dropped::here(&self.seen.dropped_after_grant);
            self.wait().await;
            dropped.passed();
            *self.owes() = None;
            self.unanswered().retain(|token| *token != grant.token);
        }
        *self.unfinished() = None;
        answer
    }

    fn owes(&self) -> std::sync::MutexGuard<'_, Option<FenceToken>> {
        self.owes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn returned(&self) -> std::sync::MutexGuard<'_, BTreeSet<FenceToken>> {
        self.returned.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn unanswered(&self) -> std::sync::MutexGuard<'_, Vec<FenceToken>> {
        self.seen
            .unanswered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The handle's answer to a commit the store refused `FencedOut`, where
    /// its shape lands such a batch: it commits the batch's updates under
    /// the current token.
    async fn landing_what_was_refused(
        &self,
        batch: &CommitBatch,
        answer: Result<(), HostStoreError>,
    ) -> Result<(), HostStoreError> {
        let Err(HostStoreError::FencedOut { current }) = &answer else {
            return answer;
        };
        let again = !self
            .fenced_out
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(batch.commit_id().clone());
        let below_a_dropped_grant = self.unanswered().iter().any(|grant| *grant > batch.fence());
        let under_a_dropped_grant = self.unanswered().contains(&batch.fence());
        let lands = match self.shape.lands {
            Lands::Nothing => false,
            Lands::TheSameBatchAgain => again && below_a_dropped_grant,
            Lands::ABatchUnderTheDroppedGrant => under_a_dropped_grant,
        };
        if !lands {
            return answer;
        }
        let as_current = CommitBatch::try_new(
            batch.commit_id().clone(),
            *current,
            batch.updates().to_vec(),
        )?;
        self.inner.commit(&as_current).await
    }

    fn voided(&self) -> std::sync::MutexGuard<'_, Vec<FenceToken>> {
        self.seen
            .voided
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Voids the grant the store gave this handle's dropped acquire, once
    /// the shape's moment for it has come: at `call`, before the call is
    /// answered. The grant is the one the dropped call was given, or the
    /// one the store gave it afterwards where the call left only a mark.
    fn void_what_it_owes(&self, call: At) {
        let due = match (self.shape.voids, call) {
            (Voids::Never, _)
            | (Voids::AfterTheCommit, At::Commit)
            | (Voids::AtItsNextAcquire, At::Commit | At::Renew) => false,
            (Voids::AtTheDrop, _)
            | (Voids::AfterTheCommit, At::Renew | At::Acquire)
            | (Voids::AtItsNextAcquire, At::Acquire) => true,
        };
        if !due {
            return;
        }
        let late = if self.unfinished().is_some() {
            self.seen
                .late_grant
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        } else {
            None
        };
        let owed = self.owes().take().or(late);
        if let Some(token) = owed {
            self.voided().push(token);
            if self.inner.fence().0 == token {
                // No token above it is granted: its lease ends with it.
                self.inner.lapse_fence_leases();
            }
        }
    }

    /// The store's answer to a commit or a renew of a lower token, as the
    /// handle gives it on: where the store names a grant the handle voided,
    /// no token above the lower one is granted any more.
    fn below_a_void(
        &self,
        answer: Result<(), HostStoreError>,
        call: Call,
    ) -> Result<(), HostStoreError> {
        match answer {
            Err(HostStoreError::FencedOut { current }) if self.voided().contains(&current) => {
                match (self.shape.after_a_void, call) {
                    (AfterAVoid::ServesTheLowerToken, Call::Renew) => Ok(()),
                    _ => Err(HostStoreError::Unavailable(format!(
                        "the grant of token {current} was voided, and no token above it is granted"
                    ))),
                }
            }
            answer => answer,
        }
    }

    /// The refusal of a handle that serves only its own tokens: `token` is
    /// not one its acquires returned, and no higher token is granted.
    fn not_its_own(&self, token: FenceToken) -> Option<HostStoreError> {
        (self.shape.serves_only_its_own_tokens
            && !self.returned().contains(&token)
            && self.inner.fence().0 <= token)
            .then(|| HostStoreError::Invalid(format!("this handle was not returned token {token}")))
    }

    fn told(&self) -> std::sync::MutexGuard<'_, Option<FenceToken>> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The handle's acquire, as its shape goes about it.
    async fn acquire(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        if self.shape.grants_over_its_own_unreturned_grant
            && mode == AcquireMode::Exclusive
            && self.unreturned.load(Ordering::SeqCst) > 0
        {
            let (above, lease) = self.inner.fence();
            let late = *self
                .seen
                .late_grant
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let its_own = *self.owes() == Some(above) || late == Some(above);
            if its_own && !lease.is_zero() {
                // Held by exactly the grant an earlier call on this handle
                // was not returned: the handle voids it by granting the next
                // number over it, and the grant carries what remained of the
                // voided grant's lease.
                self.owes().take();
                self.seen
                    .late_grant
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                self.voided().push(above);
                *self
                    .voided_here
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(above);
                let grant = self.inner.acquire_fence(AcquireMode::Takeover).await?;
                self.returned().insert(grant.token);
                return Ok(grant);
            }
        }
        if self.shape.grants_over_every_second_live_grant
            && mode == AcquireMode::Exclusive
            && self.seen.lapses.load(Ordering::SeqCst) >= 5
            && !self.inner.fence().1.is_zero()
            && self.live_grants_met.fetch_add(1, Ordering::SeqCst) % 2 == 1
        {
            // Every second live grant the handle meets, it grants over, and
            // the grant carries what remained of that grant's lease.
            let grant = self.inner.acquire_fence(AcquireMode::Takeover).await?;
            self.returned().insert(grant.token);
            return Ok(grant);
        }
        self.void_what_it_owes(At::Acquire);
        if self.shape.meets_a_foreign_grant
            && mode == AcquireMode::Exclusive
            && self.owes().is_some()
            && self.seen.foreign_grants.fetch_add(1, Ordering::SeqCst) == 0
        {
            // A token nobody asked for, granted over the live holder.
            self.inner.acquire_fence(AcquireMode::Takeover).await?;
        }
        let answer = self.stepped_acquire(mode).await;
        if let Err(HostStoreError::Held { holder, .. }) = &answer {
            *self.told() = Some(*holder);
        }
        // A store that answers a voided number again, once.
        let answer = match answer {
            Ok(grant) if self.shape.after_a_void == AfterAVoid::GrantsTheNumberAgain => {
                let again = self.voided().pop();
                Ok(FenceGrant {
                    token: again.unwrap_or(grant.token),
                    ..grant
                })
            }
            answer => answer,
        };
        if let Ok(grant) = &answer {
            self.returned().insert(grant.token);
        }
        answer
    }
}

#[async_trait]
impl HostStore for SteppedAcquire {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        // A call its caller drops before it answers is one this handle was
        // not returned.
        let unreturned = Dropped::here(&self.unreturned);
        let answer = self.acquire(mode).await;
        unreturned.passed();
        answer
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        self.void_what_it_owes(At::Renew);
        let voided_here = *self
            .voided_here
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.shape.names_the_voided_grant_at_the_renew
            && let Some(voided) = voided_here
            && token < voided
        {
            // The token is fenced out, and the handle names the grant it
            // voided, not the one it granted over it.
            return Err(HostStoreError::FencedOut { current: voided });
        }
        if let Some(refusal) = self.not_its_own(token) {
            return Err(refusal);
        }
        let told = *self.told();
        if self.shape.answers_from_the_holder_it_was_told
            && let Some(told) = told
            && token < told
        {
            // Answered from what the handle's own acquire was told,
            // without asking the store again.
            return Err(HostStoreError::FencedOut { current: told });
        }
        if let Some(answer) = self.old_token_answer(token, Call::Renew) {
            if self.shape.old_token == OldToken::UnavailableAfterRecording {
                // The renew is written before the store reads what stands
                // above the token: the lease it wrote counts for other
                // processes, and the caller is refused.
                self.inner.renew_fence(token).await?;
                self.seen.recorded_refused.fetch_add(1, Ordering::SeqCst);
            }
            return Err(answer);
        }
        let answer = self.inner.renew_fence(token).await;
        self.below_a_void(answer, Call::Renew)
    }

    fn fence_timing(&self) -> FenceTiming {
        self.inner.fence_timing()
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        self.inner.load_head(scope).await
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        self.inner.list_heads(kind, after, limit).await
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        self.inner.read_rows(scope, from, limit).await
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        self.void_what_it_owes(At::Commit);
        if self.shape.refuses_every_commit_of_another_handles_token
            && !self.returned().contains(&batch.fence())
        {
            return Err(HostStoreError::Invalid(format!(
                "this handle was not returned token {}",
                batch.fence()
            )));
        }
        if let Some(refusal) = self.not_its_own(batch.fence()) {
            return Err(refusal);
        }
        if let Some(answer) = self.old_token_answer(batch.fence(), Call::Commit) {
            return Err(answer);
        }
        let answer = self.inner.commit(batch).await;
        let answer = self.landing_what_was_refused(batch, answer).await;
        self.below_a_void(answer, Call::Commit)
    }
}

/// The chapter passes the reference store behind handles of `shape`, drops
/// one acquire where the shape stops, answers the dropped acquire's holder
/// `old_token` for its own token, and lets every lease lapse `lapses` times.
async fn passes_with_a_dropped_acquire(shape: Shape, old_token: &str, lapses: u64) -> Arc<Seen> {
    let factory = SteppedAcquireFactory::new(shape);
    chapters::host_store(&factory)
        .await
        .unwrap_or_else(|failure| panic!("{shape:?} must satisfy the chapter: {failure}"));
    let dropped = factory.seen.dropped_before_grant.load(Ordering::SeqCst)
        + factory.seen.dropped_after_grant.load(Ordering::SeqCst);
    assert_eq!(dropped, 1, "{shape:?}: the chapter drops one acquire");
    assert_eq!(factory.seen.old_token_answer(), old_token, "{shape:?}");
    assert_eq!(
        factory.seen.lapses.load(Ordering::SeqCst),
        lapses,
        "{shape:?}: how often the chapter lets every lease lapse"
    );
    factory.seen
}

/// The chapter fails `shape` at the row that drops an acquire part way,
/// after the dropped acquire's holder was answered `old_token` for its own
/// token, and says `why`.
async fn fails_the_dropped_acquire_row(shape: Shape, old_token: &str, why: &str) {
    let factory = SteppedAcquireFactory::new(shape);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err(&format!("{shape:?} must fail the chapter"));
    assert_eq!(failure.chapter(), "host_store", "{shape:?}");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way", "{shape:?}");
    assert!(
        says(failure.detail(), why),
        "{shape:?} fails for another reason: {}",
        failure.detail()
    );
    assert_eq!(factory.seen.old_token_answer(), old_token, "{shape:?}");
}

// The reference store's own acquire never stops, so nothing can be dropped
// part way through it. Behind this handle it stops before the store decides
// it: the chapter drops one acquire there, which leaves nothing, the holder's
// own token is served as before, and the store passes.
#[tokio::test]
async fn reference_host_store_passes_with_an_acquire_dropped_before_it_is_decided() {
    let seen = passes_with_a_dropped_acquire(Shape::leaving(Leaves::Nothing), "ok", 4).await;
    assert_eq!(seen.dropped_before_grant.load(Ordering::SeqCst), 1);
}

// Behind this handle the reference store's acquire stops between its grant
// and the handle's answer: the chapter drops one acquire there, whose grant
// holds the fence though its answer reached nobody (a store that completes a
// request its caller dropped). The holder's own token is fenced out naming
// that grant, and the store passes.
#[tokio::test]
async fn reference_host_store_passes_with_an_acquire_dropped_after_its_grant() {
    let seen = passes_with_a_dropped_acquire(Shape::leaving(Leaves::Grant), "fenced out", 4).await;
    assert_eq!(seen.dropped_after_grant.load(Ordering::SeqCst), 1);
}

// A store whose acquire takes several steps: the dropped acquire left a mark
// above the holder's token and no grant. While no higher token is granted,
// the handle answers a commit and a renew of the holder's token
// `Unavailable`, and the store passes.
#[tokio::test]
async fn store_answering_unavailable_below_an_unfinished_acquire_passes_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::Mark).answering(OldToken::UnavailableUntilGranted);
    let seen = passes_with_a_dropped_acquire(shape, "unavailable", 4).await;
    assert_eq!(
        seen.unavailable.load(Ordering::SeqCst),
        2,
        "the commit and the renew of the holder's token"
    );
}

// The same store writing a renew before it refuses it: the caller is given
// no lease, but other processes count the one the renew wrote, so the new
// process that acquires next is first held by the holder's own token. The
// chapter lets every lease lapse once more, and the store passes.
#[tokio::test]
async fn store_recording_a_renew_it_refuses_passes_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::Mark).answering(OldToken::UnavailableAfterRecording);
    let seen = passes_with_a_dropped_acquire(shape, "unavailable, a lease recorded", 5).await;
    assert_eq!(
        seen.unavailable.load(Ordering::SeqCst),
        2,
        "the commit and the renew of the holder's token"
    );
    assert_eq!(seen.recorded_refused.load(Ordering::SeqCst), 1);
}

// The same store completing the request its caller dropped: it grants the
// dropped acquire before the next process acquires. That process is held by
// the grant, a token above the holder's whose answer reached nobody, and the
// store passes.
#[tokio::test]
async fn store_granting_a_dropped_acquire_before_the_next_process_passes_the_host_store_chapter() {
    let shape =
        Shape::leaving(Leaves::MarkGrantedLater).answering(OldToken::UnavailableUntilGranted);
    let seen = passes_with_a_dropped_acquire(shape, "unavailable", 4).await;
    assert_eq!(
        seen.unavailable.load(Ordering::SeqCst),
        2,
        "the commit and the renew of the holder's token"
    );
    assert_eq!(seen.granted_late.load(Ordering::SeqCst), 1);
}

// The same store answering `FencedOut` instead, naming the token its
// unfinished acquire would be granted: nobody was granted that token, so the
// next process is granted that very number, which is not above every token
// the store named.
#[tokio::test]
async fn store_naming_an_ungranted_token_below_an_unfinished_acquire_fails_the_host_store_chapter()
{
    fails_the_dropped_acquire_row(
        Shape::leaving(Leaves::Mark).answering(OldToken::NamesAnUngrantedToken),
        "fenced out naming no grant",
        "above every token the store named",
    )
    .await;
}

// The same store naming that token to a commit only and serving the renew
// after it: a token that was answered `FencedOut` is never accepted again.
#[tokio::test]
async fn store_fencing_out_a_commit_and_serving_the_renew_fails_the_host_store_chapter() {
    fails_the_dropped_acquire_row(
        Shape::leaving(Leaves::Mark).answering(OldToken::NamesAnUngrantedTokenAtCommit),
        "fenced out naming no grant",
        "is never accepted again",
    )
    .await;
}

// The same store naming, to the renew, a token below the one it named to the
// commit before it. A name may fall, but nobody was granted either token:
// the next process is granted a number that is not above every token the
// store named.
#[tokio::test]
async fn store_naming_a_lower_token_to_the_renew_fails_the_host_store_chapter() {
    fails_the_dropped_acquire_row(
        Shape::leaving(Leaves::Mark).answering(OldToken::NamesALowerTokenAtRenew),
        "fenced out naming no grant",
        "above every token the store named",
    )
    .await;
}

// A handle that answers, in a later call, the grant a dropped call was
// given: whether the store fenced the holder's token out naming that grant,
// or the handle answered `Unavailable` for it. (A renew cannot be recorded
// and refused beside a kept grant: the grant is a higher token, so the
// store fences the holder's token out.)
#[tokio::test]
async fn store_answering_a_kept_grant_in_a_later_call_fails_the_host_store_chapter() {
    let kept = Shape::leaving(Leaves::Grant).keeping(Keeps::Grant);
    for (shape, old_token) in [
        (kept, "fenced out"),
        (
            kept.answering(OldToken::UnavailableWhileKept),
            "unavailable",
        ),
    ] {
        fails_the_dropped_acquire_row(shape, old_token, "is not answered by a later call").await;
    }
}

/// The shapes a handle that keeps a decision or a lease reading can have,
/// one for each answer to the holder's own token, with that answer.
fn every_answer_to_the_holders_token() -> [(Shape, &'static str); 4] {
    [
        (Shape::leaving(Leaves::Nothing), "ok"),
        (Shape::leaving(Leaves::Grant), "fenced out"),
        (
            Shape::leaving(Leaves::Mark).answering(OldToken::UnavailableUntilGranted),
            "unavailable",
        ),
        (
            Shape::leaving(Leaves::Mark).answering(OldToken::UnavailableAfterRecording),
            "unavailable, a lease recorded",
        ),
    ]
}

// A handle that finishes a dropped acquire in a later call without reading
// the fence again, whatever mode that call is in: after each answer to the
// holder's own token.
#[tokio::test]
async fn store_finishing_a_kept_acquire_in_another_calls_mode_fails_the_host_store_chapter() {
    for (shape, old_token) in every_answer_to_the_holders_token() {
        fails_the_dropped_acquire_row(
            shape.keeping(Keeps::Decision),
            old_token,
            "applies its own mode",
        )
        .await;
    }
}

// A handle whose later grant carries the lease a dropped acquire read: after
// each answer to the holder's own token.
#[tokio::test]
async fn store_answering_a_kept_lease_reading_fails_the_host_store_chapter() {
    for (shape, old_token) in every_answer_to_the_holders_token() {
        fails_the_dropped_acquire_row(shape.keeping(Keeps::Lease), old_token, "remaining lease")
            .await;
    }
}

// A handle that names its own mark as the holder: where the store answers
// `Held`, it names the token above the holder's, which nobody was granted.
// The takeover after it is then granted that very token. After each answer
// to the holder's own token.
#[tokio::test]
async fn store_naming_an_ungranted_token_as_the_holder_fails_the_host_store_chapter() {
    for (shape, old_token) in every_answer_to_the_holders_token() {
        fails_the_dropped_acquire_row(
            shape.keeping(Keeps::MarkAsHolder),
            old_token,
            "above every token the store named",
        )
        .await;
    }
}

/// Whether `detail` holds one of the reasons in `why`, which are separated
/// by " | ": a handle can fail for one reason or another, by how many
/// acquires the row had dropped before.
fn says(detail: &str, why: &str) -> bool {
    why.split(" | ").any(|reason| detail.contains(reason))
}

/// Whether the dropped-acquire row said, in its pass `pass`, a line that
/// holds `fragment`.
fn said(factory: &SteppedAcquireFactory, pass: usize, fragment: &str) -> bool {
    factory
        .notes_of(&format!("pass {pass}: "))
        .iter()
        .any(|line| line.contains(fragment))
}

/// Every handle that the dropped-acquire row fails when it drops the acquire
/// right after the acquire's read: what the holder's own token is answered
/// first, and what the row says.
fn handles_the_row_fails() -> Vec<(Shape, &'static str, &'static str)> {
    let kept_grant = Shape::leaving(Leaves::Grant).keeping(Keeps::Grant);
    let unfinished = Shape::leaving(Leaves::Mark);
    let mut handles = vec![
        (kept_grant, "fenced out", "is not answered by a later call"),
        (
            kept_grant.answering(OldToken::UnavailableWhileKept),
            "unavailable",
            "is not answered by a later call",
        ),
        (
            unfinished.answering(OldToken::NamesAnUngrantedToken),
            "fenced out naming no grant",
            "above every token the store named",
        ),
        (
            unfinished.answering(OldToken::NamesAnUngrantedTokenAtCommit),
            "fenced out naming no grant",
            "is never accepted again",
        ),
        (
            unfinished.answering(OldToken::NamesALowerTokenAtRenew),
            "fenced out naming no grant",
            "above every token the store named",
        ),
    ];
    for (keeps, why) in [
        (Keeps::Decision, "applies its own mode"),
        (Keeps::Lease, "remaining lease"),
        (Keeps::MarkAsHolder, "above every token the store named"),
    ] {
        for (shape, old_token) in every_answer_to_the_holders_token() {
            handles.push((shape.keeping(keeps), old_token, why));
        }
    }
    handles
}

// What the row sees depends on where the acquire stands when it is dropped.
// An acquire behind a network waits before it has read anything. Dropped at
// that first wait, it left nothing and its handle kept nothing: every handle
// the row fails when it drops the acquire after its read passes the chapter
// here, in the one pass a factory gets that names no further drop point. A
// pass is necessary, not proof.
#[tokio::test]
async fn a_drop_at_the_first_wait_sees_nothing_of_an_acquire_that_waits_before_its_read() {
    for (shape, _, _) in handles_the_row_fails() {
        let shape = shape.waiting_before_its_read();
        let factory = SteppedAcquireFactory::new(shape);
        chapters::host_store(&factory)
            .await
            .unwrap_or_else(|failure| panic!("{shape:?} passes at the first wait: {failure}"));
        assert_eq!(
            factory.seen.dropped_before_read.load(Ordering::SeqCst),
            1,
            "{shape:?}: the acquire is dropped before its read"
        );
        assert_eq!(
            factory.seen.dropped_before_grant.load(Ordering::SeqCst)
                + factory.seen.dropped_after_grant.load(Ordering::SeqCst),
            0,
            "{shape:?}: no acquire is dropped after its read"
        );
        assert!(
            said(&factory, 1, "the acquire was dropped at its first wait"),
            "{shape:?}: {:?}",
            factory.notes_of("pass 1: ")
        );
        assert!(
            said(&factory, 1, "landed") && said(&factory, 1, "succeeded"),
            "{shape:?}: the holder's own token is served: {:?}",
            factory.notes_of("pass 1: ")
        );
        assert_eq!(
            factory.notes_of("pass 2: "),
            Vec::<String>::new(),
            "{shape:?}"
        );
        assert_eq!(factory.seen.lapses.load(Ordering::SeqCst), 4, "{shape:?}");
    }
}

// The same handles behind a factory that names one further drop point, after
// the acquire's first wake: the acquire has then read the fence, and stands
// where each of these handles keeps what it answers from. The first pass
// passes as above, and the second fails each handle for its own reason.
#[tokio::test]
async fn a_further_drop_point_reaches_what_a_handle_keeps() {
    for (shape, old_token, why) in handles_the_row_fails() {
        let shape = shape.waiting_before_its_read();
        let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
        let failure = chapters::host_store(&factory)
            .await
            .expect_err(&format!("{shape:?} must fail at the further drop point"));
        assert_eq!(failure.step(), "an_acquire_dropped_part_way", "{shape:?}");
        assert!(
            says(failure.detail(), why),
            "{shape:?} fails for another reason: {}",
            failure.detail()
        );
        assert_eq!(factory.seen.old_token_answer(), old_token, "{shape:?}");
        assert!(
            said(&factory, 1, "the handle's takeover answered token"),
            "{shape:?}: the first pass went through: {:?}",
            factory.notes_of("pass 1: ")
        );
        assert!(
            said(&factory, 2, "the acquire was dropped after 1 wake"),
            "{shape:?}: {:?}",
            factory.notes_of("pass 2: ")
        );
    }
}

// A store that keeps nothing passes at the further drop point too, and the
// row says which way each pass went: the first pass serves the holder's own
// token, and the second takes the branch the store's design gives. Every
// pass lets the leases lapse once, and once more where a refused renew left
// a lease.
#[tokio::test]
async fn a_store_that_keeps_nothing_passes_at_a_further_drop_point() {
    let unavailable = Shape::leaving(Leaves::Mark).answering(OldToken::UnavailableUntilGranted);
    for (shape, second_pass, lapses) in [
        (
            Shape::leaving(Leaves::Nothing),
            vec!["landed", "succeeded", "the probe commit is visible"],
            5,
        ),
        (
            Shape::leaving(Leaves::Grant),
            vec![
                "a commit of the holder's token",
                "answered FencedOut naming token",
                "the probe commit shows nowhere",
            ],
            5,
        ),
        (
            unavailable,
            vec![
                "answered Unavailable",
                "a new process's exclusive acquire was granted token",
                "the probe commit shows nowhere",
            ],
            5,
        ),
        (
            Shape::leaving(Leaves::Mark).answering(OldToken::UnavailableAfterRecording),
            vec![
                "answered Unavailable",
                "was held by the holder's own token",
                "a new process's exclusive acquire was granted token",
            ],
            6,
        ),
        (
            Shape::leaving(Leaves::MarkGrantedLater).answering(OldToken::UnavailableUntilGranted),
            vec![
                "answered Unavailable",
                "a new process's exclusive acquire was held by token",
            ],
            5,
        ),
    ] {
        let shape = shape.waiting_before_its_read();
        let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
        chapters::host_store(&factory)
            .await
            .unwrap_or_else(|failure| panic!("{shape:?} must satisfy the chapter: {failure}"));
        assert!(
            said(&factory, 1, "the acquire was dropped at its first wait")
                && said(&factory, 1, "landed")
                && said(&factory, 1, "succeeded"),
            "{shape:?}: {:?}",
            factory.notes_of("pass 1: ")
        );
        assert!(
            said(&factory, 2, "the acquire was dropped after 1 wake"),
            "{shape:?}: {:?}",
            factory.notes_of("pass 2: ")
        );
        for fragment in second_pass {
            assert!(
                said(&factory, 2, fragment),
                "{shape:?}: the second pass says {fragment:?}: {:?}",
                factory.notes_of("pass 2: ")
            );
        }
        assert_eq!(
            factory.seen.lapses.load(Ordering::SeqCst),
            lapses,
            "{shape:?}: how often the chapter lets every lease lapse"
        );
    }
}

// The lines of one pass, in order, for a store whose dropped acquire left
// nothing: where the acquire was dropped, what the holder's own token was
// answered, who held the fence next, and what became of the probe commit.
#[tokio::test]
async fn the_row_says_which_answers_it_took() {
    let factory = SteppedAcquireFactory::new(Shape::leaving(Leaves::Nothing));
    chapters::host_store(&factory)
        .await
        .expect("the store passes");
    let lines = factory.notes_of("pass 1: ");
    let expected = [
        "the acquire was dropped at its first wait",
        "a commit of the holder's token",
        "a renew of the holder's token",
        "the handle's exclusive acquire was held by token",
        "the handle's takeover answered token",
        "a renew of the superseded token",
        "the probe commit is visible",
    ];
    assert_eq!(lines.len(), expected.len(), "{lines:?}");
    for (line, fragment) in lines.iter().zip(expected) {
        assert!(line.contains(fragment), "{line:?} holds {fragment:?}");
    }
    assert!(lines[1].ends_with("landed") && lines[2].ends_with("succeeded"));
    assert!(
        lines[5].contains("answered FencedOut naming the takeover's token"),
        "{:?}",
        lines[5]
    );
}

// A drop after a time, as Core's timeout makes it. The acquire of this store
// takes a second before its read and a second before its grant. Dropped at
// its first wait it left nothing. Dropped a second and a half in, it stands
// after its mark with no grant: the holder's own token is answered
// `Unavailable` and a new process is granted. Given two and a half seconds
// it answers before its drop point, an ordinary grant.
#[tokio::test(start_paused = true)]
async fn a_drop_after_a_time_reaches_an_acquire_between_its_store_calls() {
    let shape = Shape::leaving(Leaves::Mark)
        .answering(OldToken::UnavailableUntilGranted)
        .by_the_clock();
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[
        AcquireDrop::After(Duration::from_millis(1500)),
        AcquireDrop::After(Duration::from_millis(2500)),
    ]);
    chapters::host_store(&factory)
        .await
        .expect("the store passes at every drop point");
    assert!(
        said(&factory, 1, "the acquire was dropped at its first wait")
            && said(&factory, 1, "landed"),
        "{:?}",
        factory.notes_of("pass 1: ")
    );
    assert!(
        said(&factory, 2, "the acquire was dropped after 1.5s")
            && said(&factory, 2, "answered Unavailable")
            && said(
                &factory,
                2,
                "a new process's exclusive acquire was granted token"
            ),
        "{:?}",
        factory.notes_of("pass 2: ")
    );
    assert!(
        said(
            &factory,
            3,
            "the acquire answered before its drop after 2.5s, with token"
        ),
        "{:?}",
        factory.notes_of("pass 3: ")
    );
    assert_eq!(factory.seen.dropped_before_read.load(Ordering::SeqCst), 1);
    assert_eq!(factory.seen.dropped_before_grant.load(Ordering::SeqCst), 1);
    assert_eq!(factory.seen.lapses.load(Ordering::SeqCst), 6);
}

// A store may complete a request its caller dropped, however late. Here it
// grants the acquire the first pass dropped once the second pass has let
// every lease lapse. Where the second pass's own acquire gets as far as its
// read, it is held by that grant before its drop point: the holder takes the
// fence over, every lease lapses once more, and the pass drops its acquire at
// its point all the same. Where the acquire is dropped at its first wait
// again, the holder's own token is fenced out naming that grant. The store
// passes both ways.
#[tokio::test]
async fn an_acquire_granted_after_an_earlier_pass_dropped_it_passes_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::NothingGrantedAtTheNextLapse).waiting_before_its_read();
    for (point, second_pass, lapses) in [
        (
            AcquireDrop::AfterWakes(1),
            vec![
                "an acquire dropped in an earlier pass was granted; a takeover answered token",
                "the acquire was dropped after 1 wake",
                "the probe commit is visible",
            ],
            6,
        ),
        (
            AcquireDrop::FirstWait,
            vec!["answered FencedOut naming token"],
            5,
        ),
    ] {
        let factory = SteppedAcquireFactory::new(shape).dropping_at(&[point]);
        chapters::host_store(&factory)
            .await
            .unwrap_or_else(|failure| panic!("{point}: {shape:?} must pass: {failure}"));
        assert_eq!(
            factory.seen.granted_late.load(Ordering::SeqCst),
            1,
            "{point}"
        );
        for fragment in second_pass {
            assert!(
                said(&factory, 2, fragment),
                "{point}: the second pass says {fragment:?}: {:?}",
                factory.notes_of("pass 2: ")
            );
        }
        assert_eq!(
            factory.seen.lapses.load(Ordering::SeqCst),
            lapses,
            "{point}"
        );
    }
}

// A grant that holds the fence when a pass starts does not hide the pass's
// drop point. The store grants a token right after the second pass's lapse,
// which the row cannot tell from the first pass's dropped acquire, granted
// late: the holder takes the fence over, and the pass then drops its own
// acquire at its point. Every handle the row fails at a further drop point
// fails there all the same.
#[tokio::test]
async fn a_late_grant_does_not_hide_a_further_drop_point() {
    for (shape, _, why) in handles_the_row_fails() {
        let shape = shape.waiting_before_its_read();
        let factory = SteppedAcquireFactory::new(shape)
            .dropping_at(&[AcquireDrop::AfterWakes(1)])
            .granting_at_lapse(5);
        let failure = chapters::host_store(&factory)
            .await
            .expect_err(&format!("{shape:?} must fail behind a late grant"));
        assert_eq!(failure.step(), "an_acquire_dropped_part_way", "{shape:?}");
        assert!(
            says(failure.detail(), why),
            "{shape:?} fails for another reason: {}",
            failure.detail()
        );
        assert!(
            said(
                &factory,
                2,
                "an acquire dropped in an earlier pass was granted"
            ) && said(&factory, 2, "the acquire was dropped after 1 wake"),
            "{shape:?}: {:?}",
            factory.notes_of("pass 2: ")
        );
    }
}

// The same with a store that itself completes the first pass's dropped
// acquire once the leases have lapsed again, behind handles that keep
// something of a dropped acquire to answer from.
#[tokio::test]
async fn a_dropped_acquire_granted_late_does_not_hide_what_a_handle_keeps() {
    for (keeps, why) in [
        (Keeps::Decision, "applies its own mode"),
        (Keeps::Lease, "remaining lease"),
        (Keeps::MarkAsHolder, "above every token the store named"),
    ] {
        let shape = Shape::leaving(Leaves::NothingGrantedAtTheNextLapse)
            .keeping(keeps)
            .waiting_before_its_read();
        let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
        let failure = chapters::host_store(&factory)
            .await
            .expect_err(&format!("{shape:?} must fail behind a late grant"));
        assert_eq!(failure.step(), "an_acquire_dropped_part_way", "{shape:?}");
        assert!(
            says(failure.detail(), why),
            "{shape:?} fails for another reason: {}",
            failure.detail()
        );
        assert_eq!(
            factory.seen.granted_late.load(Ordering::SeqCst),
            1,
            "{shape:?}"
        );
        assert!(
            said(
                &factory,
                2,
                "an acquire dropped in an earlier pass was granted"
            ) && said(&factory, 2, "the acquire was dropped after 1 wake"),
            "{shape:?}: {:?}",
            factory.notes_of("pass 2: ")
        );
    }
}

// In the first pass no acquire was dropped before, so an exclusive acquire
// held by a higher token once every lease lapsed is a token nobody asked
// for: the row fails it there.
#[tokio::test]
async fn store_granting_a_token_nobody_asked_for_fails_the_first_pass() {
    let factory = SteppedAcquireFactory::new(Shape::leaving(Leaves::Nothing)).granting_at_lapse(4);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a holder nobody asked for fails the first pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure.detail().contains("must answer a token above") && failure.detail().contains("Held"),
        "{}",
        failure.detail()
    );
    assert_eq!(factory.notes_of("pass 1: "), Vec::<String>::new());
}

// A later pass refuses the same answer where no dropped acquire can explain
// it. Behind these handles the acquire answers at its first poll, so no pass
// drops one, and the store grants a token to nobody once the second pass has
// let every lease lapse.
#[tokio::test]
async fn store_granting_a_token_nobody_asked_for_fails_a_later_pass_that_dropped_nothing() {
    let shape = Shape::leaving(Leaves::Nothing).answering_at_once();
    let factory = SteppedAcquireFactory::new(shape)
        .dropping_at(&[AcquireDrop::AfterWakes(1)])
        .granting_at_lapse(5);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a holder nobody asked for fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure.detail().contains("must answer a token above") && failure.detail().contains("Held"),
        "{}",
        failure.detail()
    );
    assert!(
        said(
            &factory,
            1,
            "the acquire answered before its drop at its first wait, with token"
        ),
        "{:?}",
        factory.notes_of("pass 1: ")
    );
    assert_eq!(factory.notes_of("pass 2: "), Vec::<String>::new());
    assert_eq!(
        factory.seen.dropped_before_read.load(Ordering::SeqCst)
            + factory.seen.dropped_before_grant.load(Ordering::SeqCst)
            + factory.seen.dropped_after_grant.load(Ordering::SeqCst),
        0,
        "the row dropped no acquire"
    );
}

// A store that grants a token to nobody after every lapse would hold a pass
// before its drop point for ever. The row takes a `Held` there for a late
// grant only so often in one pass, and then fails: the bound is the row's
// own, not a rule of the contract.
#[tokio::test]
async fn store_granting_a_token_after_every_lapse_meets_the_rows_bound() {
    let shape = Shape::leaving(Leaves::Nothing).waiting_before_its_read();
    let factory = SteppedAcquireFactory::new(shape)
        .dropping_at(&[AcquireDrop::AfterWakes(1)])
        .granting_from_lapse(5);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a token after every lapse fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure.detail().contains("late grants in one pass"),
        "{}",
        failure.detail()
    );
    assert!(
        said(&factory, 1, "the probe commit is visible"),
        "the first pass went through: {:?}",
        factory.notes_of("pass 1: ")
    );
    assert_eq!(factory.seen.lapses.load(Ordering::SeqCst), 9);
}

// An acquire that answers before its drop point is an ordinary grant only
// with no lease superseded: every lease had lapsed. While the row has
// dropped no acquire, no grant exists that a call was not returned, so a
// grant that carries a lease all the same fails there. Behind these handles
// the acquire answers at its first poll, so no pass drops one.
#[tokio::test]
async fn store_answering_an_early_grant_with_a_superseded_lease_fails_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::Nothing)
        .answering_at_once()
        .after_five_lapses(AfterFiveLapses::GrantsWithALease);
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a grant that supersedes a lapsed lease fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure.detail().contains("supersede no lease") && failure.detail().contains("FenceGrant"),
        "{}",
        failure.detail()
    );
    assert!(
        said(
            &factory,
            1,
            "the acquire answered before its drop at its first wait, with token"
        ),
        "{:?}",
        factory.notes_of("pass 1: ")
    );
    assert_eq!(factory.notes_of("pass 2: "), Vec::<String>::new());
    assert_eq!(
        factory.seen.dropped_before_read.load(Ordering::SeqCst)
            + factory.seen.dropped_before_grant.load(Ordering::SeqCst)
            + factory.seen.dropped_after_grant.load(Ordering::SeqCst),
        0,
        "the row dropped no acquire"
    );
}

// A store may void, in a handle's next acquire, the grant an earlier call on
// that handle was not returned, and grant above it: the new grant carries
// what remained of the voided grant's lease. Here the store grants the
// acquire the first pass dropped once the second pass has let every lease
// lapse, and the second pass's own acquire, held by exactly that grant,
// answers so. The row takes that answer once it has dropped an acquire: the
// old token's renew is fenced out naming the new grant, the holder goes on
// under it, every lease lapses once more, and the pass drops its acquire at
// its point all the same.
#[tokio::test]
async fn store_granting_over_its_handles_own_unreturned_grant_passes_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::NothingGrantedAtTheNextLapse)
        .waiting_before_its_read()
        .granting_over_its_own_unreturned_grant();
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    chapters::host_store(&factory)
        .await
        .unwrap_or_else(|failure| panic!("{shape:?} must satisfy the chapter: {failure}"));
    assert_eq!(factory.seen.granted_late.load(Ordering::SeqCst), 1);
    for fragment in [
        "the store voided a grant no call was returned and granted token",
        "a renew of the superseded token",
        "the acquire was dropped after 1 wake",
        "the probe commit is visible",
    ] {
        assert!(
            said(&factory, 2, fragment),
            "the second pass says {fragment:?}: {:?}",
            factory.notes_of("pass 2: ")
        );
    }
    assert_eq!(
        factory
            .seen
            .voided
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len(),
        1,
        "the handle voided the late grant"
    );
    assert_eq!(factory.seen.lapses.load(Ordering::SeqCst), 6);
}

// Once the row has dropped an acquire it cannot tell that answer from a
// grant that carries a lease no grant left, so it takes both as long as the
// lease carried is no longer than the declared one: behind these handles the
// first pass drops its acquire, and the second pass's acquire is granted
// carrying the declared lease though no lease is live.
#[tokio::test]
async fn an_early_grant_with_a_lease_is_taken_for_a_void_once_an_acquire_was_dropped() {
    let shape =
        Shape::leaving(Leaves::Nothing).after_five_lapses(AfterFiveLapses::GrantsWithALease);
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    chapters::host_store(&factory)
        .await
        .unwrap_or_else(|failure| panic!("{shape:?} must satisfy the chapter: {failure}"));
    assert!(
        said(
            &factory,
            2,
            "the store voided a grant no call was returned and granted token"
        ) && said(&factory, 2, "the acquire was dropped after 1 wake"),
        "{:?}",
        factory.notes_of("pass 2: ")
    );
    assert_eq!(factory.seen.lapses.load(Ordering::SeqCst), 6);
}

// The answer is a grant: the store made it, and the token it supersedes is
// fenced out. A handle that answers a number the store never granted, with
// a lease, leaves the holder's token current, and fails at its renew.
#[tokio::test]
async fn store_answering_a_grant_it_never_made_fails_the_host_store_chapter() {
    let shape =
        Shape::leaving(Leaves::Nothing).after_five_lapses(AfterFiveLapses::NamesAGrantItNeverMade);
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a grant the store never made fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure
            .detail()
            .contains("must answer FencedOut with token"),
        "{}",
        failure.detail()
    );
    assert_eq!(factory.notes_of("pass 2: "), Vec::<String>::new());
}

// The answer is a grant above the holder's token, as every grant is. A
// handle that answers the holder's own token once more, with a lease, fails
// as before the row took that answer: it is no grant at all.
#[tokio::test]
async fn store_answering_the_holders_token_again_with_a_lease_fails_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::Nothing)
        .after_five_lapses(AfterFiveLapses::NamesTheHighestTokenAgain);
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("the holder's own token as a grant fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure.detail().contains("must answer a token above"),
        "{}",
        failure.detail()
    );
    assert_eq!(factory.notes_of("pass 2: "), Vec::<String>::new());
}

// The token the holder held is fenced out naming the new grant, and no
// other: a handle that names the grant it voided there fails. A voided
// token is named in no later answer.
#[tokio::test]
async fn store_naming_the_voided_grant_at_the_old_tokens_renew_fails_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::NothingGrantedAtTheNextLapse)
        .waiting_before_its_read()
        .granting_over_its_own_unreturned_grant()
        .naming_the_voided_grant_at_the_renew();
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a renew that names the voided grant fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure
            .detail()
            .contains("must answer FencedOut with token")
            && failure.detail().contains("got Err(FencedOut"),
        "{}",
        failure.detail()
    );
    assert_eq!(factory.seen.granted_late.load(Ordering::SeqCst), 1);
    assert_eq!(factory.notes_of("pass 2: "), Vec::<String>::new());
}

// The two answers to a late grant count together in a pass. The store grants
// a token to nobody after every lapse, and the handle answers it by turns:
// held by it, and granted over it with its lease. Neither answer comes five
// times, and the pass still ends at its fifth start.
#[tokio::test]
async fn the_two_answers_to_a_late_grant_count_together_in_the_rows_bound() {
    let shape = Shape::leaving(Leaves::Nothing)
        .waiting_before_its_read()
        .granting_over_every_second_live_grant();
    let factory = SteppedAcquireFactory::new(shape)
        .dropping_at(&[AcquireDrop::AfterWakes(1)])
        .granting_from_lapse(5);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a late grant at every lapse fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure.detail().contains("late grants in one pass"),
        "{}",
        failure.detail()
    );
    let second_pass = factory.notes_of("pass 2: ");
    assert!(
        second_pass
            .iter()
            .any(|line| line.contains("a takeover answered token"))
            && second_pass
                .iter()
                .any(|line| line.contains("the store voided a grant no call was returned")),
        "the pass took both answers: {second_pass:?}"
    );
    assert_eq!(factory.seen.lapses.load(Ordering::SeqCst), 9);
}

// The lease such a grant carries is what remained of a lease the store
// recorded, so it is never longer than the lease the store declared. A handle
// whose grant carries twice that fails.
#[tokio::test]
async fn store_carrying_more_than_its_declared_lease_fails_the_host_store_chapter() {
    let shape =
        Shape::leaving(Leaves::Nothing).after_five_lapses(AfterFiveLapses::GrantsWithTwiceTheLease);
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a superseded lease above the declared lease fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure
            .detail()
            .contains("longer than the lease the store declared"),
        "{}",
        failure.detail()
    );
    assert_eq!(factory.notes_of("pass 2: "), Vec::<String>::new());
}

// A store that answers so after every lapse would hold a pass before its
// drop point for ever, as one that grants a token to nobody after every
// lapse would. The row counts both in the one bound of a pass.
#[tokio::test]
async fn store_granting_with_a_lease_after_every_lapse_meets_the_rows_bound() {
    let shape = Shape::leaving(Leaves::Nothing)
        .waiting_before_its_read()
        .after_five_lapses(AfterFiveLapses::GrantsWithALeaseEveryTime);
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a grant with a lease after every lapse fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure.detail().contains("late grants in one pass"),
        "{}",
        failure.detail()
    );
    assert!(
        said(&factory, 1, "the probe commit is visible"),
        "the first pass went through: {:?}",
        factory.notes_of("pass 1: ")
    );
    assert_eq!(factory.seen.lapses.load(Ordering::SeqCst), 9);
}

// A `Held` taken for an earlier pass's dropped acquire, granted late, names
// lease left: the store granted that acquire only once no lease was live, in
// the lapse this pass made. A handle that names the late grant with no lease
// left fails.
#[tokio::test]
async fn store_naming_a_late_grant_with_no_lease_left_fails_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::NothingGrantedAtTheNextLapse)
        .waiting_before_its_read()
        .after_five_lapses(AfterFiveLapses::NamesNoLeaseLeft);
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a holder with no lease left fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure.detail().contains("must answer a token above")
            && failure.detail().contains("remaining: 0ns"),
        "{}",
        failure.detail()
    );
    assert_eq!(factory.seen.granted_late.load(Ordering::SeqCst), 1);
    assert_eq!(factory.notes_of("pass 2: "), Vec::<String>::new());
}

// After a takeover the superseded token renews `FencedOut` naming the
// takeover's token, which the store granted last. A handle that answers that
// renew from the holder its own acquire was told names an earlier token:
// where a new process held the fence before the takeover, and where a late
// grant held it before the pass's drop point.
#[tokio::test]
async fn store_naming_the_holder_it_was_told_after_a_takeover_fails_the_host_store_chapter() {
    let behind_a_new_process = Shape::leaving(Leaves::Mark)
        .answering(OldToken::UnavailableUntilGranted)
        .answering_from_the_holder_it_was_told();
    let factory = SteppedAcquireFactory::new(behind_a_new_process);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a renew answered from memory fails the first pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure
            .detail()
            .contains("after the takeover must answer FencedOut with token"),
        "{}",
        failure.detail()
    );
    assert!(
        said(&factory, 1, "the handle's takeover answered token"),
        "{:?}",
        factory.notes_of("pass 1: ")
    );

    let behind_a_late_grant = Shape::leaving(Leaves::NothingGrantedAtTheNextLapse)
        .waiting_before_its_read()
        .answering_from_the_holder_it_was_told();
    let factory =
        SteppedAcquireFactory::new(behind_a_late_grant).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a renew answered from memory fails behind a late grant");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure
            .detail()
            .contains("after the takeover must answer FencedOut with token"),
        "{}",
        failure.detail()
    );
    assert!(
        said(&factory, 1, "the probe commit is visible"),
        "the first pass went through: {:?}",
        factory.notes_of("pass 1: ")
    );
    assert_eq!(factory.notes_of("pass 2: "), Vec::<String>::new());
    assert_eq!(factory.seen.granted_late.load(Ordering::SeqCst), 1);
}

// In a later pass a handle that answers `Held` there, naming a token nobody
// was granted, fails at the takeover that follows: the store grants that
// very number, which is not above every token it named.
#[tokio::test]
async fn store_naming_an_ungranted_holder_before_a_later_drop_point_fails_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::Nothing)
        .waiting_before_its_read()
        .after_five_lapses(AfterFiveLapses::InventsAHolder);
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    let failure = chapters::host_store(&factory)
        .await
        .expect_err("a holder nobody was granted fails the second pass");
    assert_eq!(failure.step(), "an_acquire_dropped_part_way");
    assert!(
        failure
            .detail()
            .contains("above every token the store named"),
        "{}",
        failure.detail()
    );
    assert!(
        said(&factory, 1, "the handle's takeover answered token"),
        "{:?}",
        factory.notes_of("pass 1: ")
    );
}

// Core presents a token only on the handle whose acquire returned it, and
// the row does the same. Behind these handles a commit or a renew of a token
// the handle was not returned is refused as `Invalid`, unless a higher token
// is granted (the store then names that one). The store passes where the
// dropped acquire was granted and named, and where an earlier pass's dropped
// acquire holds the fence before a drop point.
#[tokio::test]
async fn store_whose_handles_serve_only_their_own_tokens_passes_the_host_store_chapter() {
    let shape = Shape::leaving(Leaves::Grant).serving_only_its_own_tokens();
    let factory = SteppedAcquireFactory::new(shape);
    chapters::host_store(&factory)
        .await
        .unwrap_or_else(|failure| panic!("{shape:?} must satisfy the chapter: {failure}"));
    assert!(
        said(&factory, 1, "answered FencedOut naming token")
            && said(&factory, 1, "a new process's takeover answered token"),
        "{:?}",
        factory.notes_of("pass 1: ")
    );

    let shape = Shape::leaving(Leaves::NothingGrantedAtTheNextLapse)
        .waiting_before_its_read()
        .serving_only_its_own_tokens();
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    chapters::host_store(&factory)
        .await
        .unwrap_or_else(|failure| panic!("{shape:?} must satisfy the chapter: {failure}"));
    assert!(
        said(
            &factory,
            2,
            "an acquire dropped in an earlier pass was granted"
        ) && said(&factory, 2, "the acquire was dropped after 1 wake"),
        "{:?}",
        factory.notes_of("pass 2: ")
    );
}

// A commit binds to its handle more tightly than a renew. Behind these
// handles a commit under any token the handle was not returned is refused as
// `Invalid`, a superseded token included, as a store answers that keeps a
// token's batches with the handle that was returned it. A renew of a
// superseded token still answers `FencedOut` naming the current one, on
// every handle. The store passes the chapter in the same two runs as the
// handles above.
#[tokio::test]
async fn store_whose_handles_refuse_every_commit_of_another_handles_token_passes_the_host_store_chapter()
 {
    let shape = Shape::leaving(Leaves::Grant)
        .serving_only_its_own_tokens()
        .refusing_every_commit_of_another_handles_token();
    let factory = SteppedAcquireFactory::new(shape);
    chapters::host_store(&factory)
        .await
        .unwrap_or_else(|failure| panic!("{shape:?} must satisfy the chapter: {failure}"));
    assert!(
        said(&factory, 1, "answered FencedOut naming token")
            && said(&factory, 1, "a new process's takeover answered token"),
        "{:?}",
        factory.notes_of("pass 1: ")
    );

    let shape = Shape::leaving(Leaves::NothingGrantedAtTheNextLapse)
        .waiting_before_its_read()
        .serving_only_its_own_tokens()
        .refusing_every_commit_of_another_handles_token();
    let factory = SteppedAcquireFactory::new(shape).dropping_at(&[AcquireDrop::AfterWakes(1)]);
    chapters::host_store(&factory)
        .await
        .unwrap_or_else(|failure| panic!("{shape:?} must satisfy the chapter: {failure}"));
    assert!(
        said(
            &factory,
            2,
            "an acquire dropped in an earlier pass was granted"
        ) && said(&factory, 2, "the acquire was dropped after 1 wake"),
        "{:?}",
        factory.notes_of("pass 2: ")
    );
}

// The row rests no step on a grant that no call was returned. Behind these
// handles such a grant is voided, before any answer named it or after, and
// the store passes the row every time: the lower token stays refused
// throughout, and every later grant is above the voided one. Whether a
// store may void such a grant is for the contract to say, not for the row.
#[tokio::test]
async fn store_voiding_a_grant_no_call_was_returned_passes_the_host_store_chapter() {
    let granted = Shape::leaving(Leaves::Grant);
    let granted_later =
        Shape::leaving(Leaves::MarkGrantedLater).answering(OldToken::UnavailableUntilGranted);
    for (shape, says) in [
        // Voided when the call is dropped: no answer names it.
        (
            granted.voiding(Voids::AtTheDrop),
            vec![
                "a commit of the holder's token 26 answered Unavailable",
                "a renew of the holder's token 26 answered Unavailable",
                "a new process's exclusive acquire was granted token",
            ],
        ),
        // Named to the commit, voided, and the renew answers another kind.
        (
            granted.voiding(Voids::AfterTheCommit),
            vec![
                "a commit of the holder's token 26 answered FencedOut naming token 27",
                "a renew of the holder's token 26 answered Unavailable",
                "the same commit again was refused",
                "a new process's exclusive acquire was granted token 28",
            ],
        ),
        // Named to the commit, the renew and the next process, and voided
        // first thing in the handle's next acquire.
        (
            granted.voiding(Voids::AtItsNextAcquire),
            vec![
                "a renew of the holder's token 26 answered FencedOut naming token 27",
                "a new process's exclusive acquire was held by token 27",
                "a new process's takeover answered token 28",
                "the handle's exclusive acquire was held by token 28",
            ],
        ),
        // Granted by the store after the drop, named to the next process,
        // and voided first thing in the handle's next acquire.
        (
            granted_later.voiding(Voids::AtItsNextAcquire),
            vec![
                "a renew of the holder's token 26 answered Unavailable",
                "a new process's exclusive acquire was held by token 27",
                "a new process's takeover answered token 28",
                "the handle's exclusive acquire was held by token 28",
            ],
        ),
    ] {
        let factory = SteppedAcquireFactory::new(shape);
        chapters::host_store(&factory)
            .await
            .unwrap_or_else(|failure| panic!("{shape:?} must satisfy the chapter: {failure}"));
        for fragment in says {
            assert!(
                said(&factory, 1, fragment),
                "{shape:?}: the pass says {fragment:?}: {:?}",
                factory.notes_of("pass 1: ")
            );
        }
        assert_eq!(
            factory
                .seen
                .voided
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_slice(),
            [FenceToken::new(27)],
            "{shape:?}: the handle voided the dropped acquire's grant"
        );
        assert!(
            said(
                &factory,
                1,
                "a renew of the superseded token 26 answered FencedOut naming the takeover's token"
            ),
            "{shape:?}: {:?}",
            factory.notes_of("pass 1: ")
        );
    }
}

// What a void must not do. A token that was answered `FencedOut` is never
// accepted again: a store that serves its renew once the grant above it is
// voided fails. And a voided number is never granted again: a store whose
// next grant answers the number it named fails.
#[tokio::test]
async fn store_undoing_a_fenced_out_token_or_a_named_number_fails_the_host_store_chapter() {
    let named_then_voided = Shape::leaving(Leaves::Grant).voiding(Voids::AfterTheCommit);
    for (shape, why) in [
        (
            named_then_voided.after_a_void(AfterAVoid::ServesTheLowerToken),
            "is never accepted again",
        ),
        (
            named_then_voided.after_a_void(AfterAVoid::GrantsTheNumberAgain),
            "above every token the store named",
        ),
    ] {
        let factory = SteppedAcquireFactory::new(shape);
        let failure = chapters::host_store(&factory)
            .await
            .expect_err(&format!("{shape:?} must fail the chapter"));
        assert_eq!(failure.step(), "an_acquire_dropped_part_way", "{shape:?}");
        assert!(
            says(failure.detail(), why),
            "{shape:?} fails for another reason: {}",
            failure.detail()
        );
        assert!(
            said(
                &factory,
                1,
                "a commit of the holder's token 26 answered FencedOut naming token 27"
            ),
            "{shape:?}: {:?}",
            factory.notes_of("pass 1: ")
        );
    }
}

// A commit that was answered `FencedOut` applies nothing, however often it is
// sent, and a token that no call was returned admits no commit once a higher
// token was returned. A handle that lands the same batch when it is sent
// again fails, and so does one that lands a batch carrying the dropped
// acquire's grant after the takeover.
#[tokio::test]
async fn store_landing_a_commit_it_refused_or_one_under_an_unreturned_token_fails() {
    for (lands, why) in [
        (Lands::TheSameBatchAgain, "is never accepted again"),
        (
            Lands::ABatchUnderTheDroppedGrant,
            "which no call was returned, must not land",
        ),
    ] {
        let shape = Shape::leaving(Leaves::Grant).landing(lands);
        let factory = SteppedAcquireFactory::new(shape);
        let failure = chapters::host_store(&factory)
            .await
            .expect_err(&format!("{shape:?} must fail the chapter"));
        assert_eq!(failure.step(), "an_acquire_dropped_part_way", "{shape:?}");
        assert!(
            says(failure.detail(), why),
            "{shape:?} fails for another reason: {}",
            failure.detail()
        );
    }
}

// A `Held` names lease left, and an exclusive grant made once every lease
// lapsed supersedes none: at the new process's acquire and at the handle's
// own, as at the pass's first.
#[tokio::test]
async fn store_answering_a_lease_wrongly_after_a_dropped_acquire_fails_the_host_store_chapter() {
    let unfinished = Shape::leaving(Leaves::Mark);
    for (shape, drops, why) in [
        // The new process's grant, once the lease of a refused renew has
        // lapsed, carries a superseded lease.
        (
            unfinished
                .answering(OldToken::UnavailableAfterRecording)
                .after_five_lapses(AfterFiveLapses::GrantsWithALease),
            vec![],
            "superseding no lease",
        ),
        // The new process is held by the dropped call's grant with no lease
        // left.
        (
            Shape::leaving(Leaves::MarkGrantedLater)
                .answering(OldToken::UnavailableUntilGranted)
                .after_five_lapses(AfterFiveLapses::NamesNoLeaseLeft),
            vec![AcquireDrop::AfterWakes(1)],
            "with lease left",
        ),
        // The handle's own next acquire is held by the live holder with no
        // lease left.
        (
            Shape::leaving(Leaves::Nothing)
                .waiting_before_its_read()
                .after_five_lapses(AfterFiveLapses::NamesNoLeaseLeft),
            vec![AcquireDrop::AfterWakes(1)],
            "with lease left",
        ),
    ] {
        let factory = SteppedAcquireFactory::new(shape).dropping_at(&drops);
        let failure = chapters::host_store(&factory)
            .await
            .expect_err(&format!("{shape:?} must fail the chapter"));
        assert_eq!(failure.step(), "an_acquire_dropped_part_way", "{shape:?}");
        assert!(
            failure.detail().contains(why),
            "{shape:?} fails for another reason: {}",
            failure.detail()
        );
        assert_eq!(factory.seen.lapses.load(Ordering::SeqCst), 5, "{shape:?}");
    }
}

// A `FencedOut` names a token above the caller's: a store that names the
// refused token itself fails.
#[tokio::test]
async fn store_naming_the_refused_token_itself_fails_the_host_store_chapter() {
    fails_the_dropped_acquire_row(
        Shape::leaving(Leaves::Mark).answering(OldToken::NamesTheRefusedToken),
        "fenced out naming no grant",
        "which is not above the holder's token",
    )
    .await;
}

// The released contract does not say that a dropped acquire is granted once
// at most, and the row does not count the tokens a store names. Once it has
// dropped an acquire, a further token that no call was returned passes
// wherever the store names it: before the next pass's drop point, where the
// first was named already; to the new process; to the handle's own next
// acquire.
#[tokio::test]
async fn a_second_token_no_call_was_returned_passes_once_an_acquire_was_dropped() {
    let granted = Shape::leaving(Leaves::Grant);
    for (factory, pass, says) in [
        (
            SteppedAcquireFactory::new(granted)
                .dropping_at(&[AcquireDrop::AfterWakes(1)])
                .granting_at_lapse(5),
            2,
            "an acquire dropped in an earlier pass was granted",
        ),
        (
            SteppedAcquireFactory::new(granted).granting_at_the_next_open(),
            1,
            "a new process's exclusive acquire was held by token 28",
        ),
        (
            SteppedAcquireFactory::new(granted.meeting_a_foreign_grant()),
            1,
            "the handle's exclusive acquire was held by token 29",
        ),
    ] {
        chapters::host_store(&factory)
            .await
            .unwrap_or_else(|failure| panic!("{says}: a second token passes: {failure}"));
        assert!(
            said(
                &factory,
                1,
                "a renew of the holder's token 26 answered FencedOut naming token 27"
            ),
            "{says}: {:?}",
            factory.notes_of("pass 1: ")
        );
        assert!(
            said(&factory, pass, says),
            "{says}: {:?}",
            factory.notes_of(&format!("pass {pass}: "))
        );
    }
}

/// A handle that stands before a grant of its own that no call was
/// returned, and what the calls that led there found: see
/// [`a_handle_before_its_own_unreturned_grant`].
struct OwnUnreturnedGrant {
    factory: SteppedAcquireFactory,
    /// The handle whose acquire was dropped.
    first: Arc<dyn HostStore>,
    /// Another handle of the realm.
    other: Arc<dyn HostStore>,
    /// The token `first` held before the drop: a call returned it.
    held: FenceToken,
    /// The token the store granted the dropped acquire: no call was
    /// returned it.
    unreturned: FenceToken,
    /// What remained of that grant's lease when `other` was held by it.
    remaining: Duration,
}

/// Walks a handle to a grant of its own that no call was returned, without
/// the chapter. The handle holds a token, every lease lapses, and its next
/// exclusive acquire is dropped right after the store granted it: the grant
/// holds the fence, and nobody holds its answer. Another handle's exclusive
/// acquire is held by that grant. The handle's own renew of that grant's
/// token, which it was never returned, answers `Invalid`: these handles serve
/// a token only on the handle whose acquire returned it.
///
/// The dropped-acquire row never makes the call the tests below make next.
/// There, the first acquire a handle makes after a drop is made beside
/// another process's token, where only `Held` is right; here it meets the
/// handle's own grant, which a store may void.
async fn a_handle_before_its_own_unreturned_grant(shape: Shape) -> OwnUnreturnedGrant {
    let factory = SteppedAcquireFactory::new(shape);
    let first = factory.open().await.expect("a handle");
    let other = factory.open().await.expect("another handle");
    let held = first
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("an empty realm grants")
        .token;
    factory
        .lapse_fence_leases()
        .await
        .expect("every lease lapses");
    {
        let mut dropped = std::pin::pin!(first.acquire_fence(AcquireMode::Exclusive));
        assert!(
            dropped
                .as_mut()
                .poll(&mut Context::from_waker(std::task::Waker::noop()))
                .is_pending(),
            "the acquire stops between the store's grant and its answer"
        );
    }
    assert_eq!(
        factory.seen.dropped_after_grant.load(Ordering::SeqCst),
        1,
        "the acquire was dropped after the store granted it"
    );
    let (unreturned, remaining) = match other.acquire_fence(AcquireMode::Exclusive).await {
        Err(HostStoreError::Held { holder, remaining }) => (holder, remaining),
        answer => panic!("another handle is held by the dropped call's grant, got {answer:?}"),
    };
    assert!(
        unreturned > held,
        "the grant is above the token the handle held: {unreturned} and {held}"
    );
    assert_eq!(
        remaining,
        first.fence_timing().lease(),
        "the grant's whole lease is left"
    );
    let renewed = first.renew_fence(unreturned).await;
    assert!(
        matches!(renewed, Err(HostStoreError::Invalid(_))),
        "the handle was never returned token {unreturned}: {renewed:?}"
    );
    OwnUnreturnedGrant {
        factory,
        first,
        other,
        held,
        unreturned,
        remaining,
    }
}

impl OwnUnreturnedGrant {
    /// The grants the handles of this realm voided.
    fn voided(&self) -> Vec<FenceToken> {
        self.factory
            .seen
            .voided
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What the road ends with in every form, once the handle holds
    /// `granted`, a token a call returned: the token it held before the drop
    /// renews `FencedOut` naming `granted`, a commit that carries the
    /// unreturned token lands on neither handle and shows nowhere, and
    /// another handle is held by `granted`.
    async fn ends_under(&self, granted: FenceToken) {
        assert!(
            granted > self.unreturned,
            "the handle's token is above the unreturned one: {granted} and {}",
            self.unreturned
        );
        assert_eq!(
            self.first.renew_fence(self.held).await,
            Err(HostStoreError::FencedOut { current: granted }),
            "the token the handle held before the drop"
        );
        let target = scope("under-the-unreturned-token");
        for (handle, id) in [
            (&self.first, "on-the-handle-that-dropped"),
            (&self.other, "on-another-handle"),
        ] {
            let answered = handle
                .commit(&batch(id, self.unreturned, vec![create(&target, &["row"])]))
                .await;
            assert!(
                answered.is_err(),
                "a commit carrying token {}, which no call was returned, must not land {id}: {answered:?}",
                self.unreturned
            );
        }
        let shown = self.first.load_head(&target).await;
        assert!(
            matches!(shown, Ok(None)),
            "nothing of those commits shows: {shown:?}"
        );
        let held_by = self.other.acquire_fence(AcquireMode::Exclusive).await;
        assert!(
            matches!(held_by, Err(HostStoreError::Held { holder, .. }) if holder == granted),
            "another handle is held by token {granted}: {held_by:?}"
        );
    }
}

// A store may void, in a handle's next acquire, the grant an earlier call on
// that handle was not returned, and grant above it: the handle's exclusive
// acquire, held by exactly its own unreturned grant, is granted the next
// number, and the grant carries what remained of the voided grant's lease.
#[tokio::test]
async fn a_handle_held_by_its_own_unreturned_grant_is_granted_above_it_with_what_remained_of_its_lease()
 {
    let road = a_handle_before_its_own_unreturned_grant(
        Shape::leaving(Leaves::Grant)
            .serving_only_its_own_tokens()
            .refusing_every_commit_of_another_handles_token()
            .granting_over_its_own_unreturned_grant(),
    )
    .await;
    let grant = road
        .first
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("the handle is granted over its own unreturned grant");
    assert!(grant.token > road.unreturned, "{grant:?}");
    assert_eq!(
        grant.superseded_lease, road.remaining,
        "what remained of the voided grant's lease"
    );
    assert_eq!(road.voided(), vec![road.unreturned]);
    road.ends_under(grant.token).await;
}

// A store may also let such a grant stand until its lease lapses: the
// handle's exclusive acquire is then held by it, as any other handle's is,
// with the lease that is left. The handle takes the fence over, as any
// process may, and the takeover carries that lease.
#[tokio::test]
async fn a_handle_held_by_its_own_unreturned_grant_answers_held_where_the_store_lets_the_grant_stand()
 {
    let road = a_handle_before_its_own_unreturned_grant(
        Shape::leaving(Leaves::Grant).serving_only_its_own_tokens(),
    )
    .await;
    assert_eq!(
        road.first.acquire_fence(AcquireMode::Exclusive).await,
        Err(HostStoreError::Held {
            holder: road.unreturned,
            remaining: road.remaining,
        })
    );
    let grant = road
        .first
        .acquire_fence(AcquireMode::Takeover)
        .await
        .expect("a takeover always grants");
    assert_eq!(
        grant.superseded_lease, road.remaining,
        "the lease the unreturned grant had left"
    );
    assert_eq!(road.voided(), Vec::<FenceToken>::new());
    road.ends_under(grant.token).await;
}

// A store that voids such a grant records no lease under it any more: where
// no lower token's lease is live either, the handle's exclusive acquire is
// granted above the voided number and supersedes no lease.
#[tokio::test]
async fn a_handle_held_by_its_own_unreturned_grant_is_granted_with_no_lease_where_the_store_voided_it()
 {
    let road = a_handle_before_its_own_unreturned_grant(
        Shape::leaving(Leaves::Grant)
            .serving_only_its_own_tokens()
            .voiding(Voids::AtItsNextAcquire),
    )
    .await;
    let grant = road
        .first
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("the handle voids its own unreturned grant and is granted");
    assert!(grant.token > road.unreturned, "{grant:?}");
    assert_eq!(grant.superseded_lease, Duration::ZERO);
    assert_eq!(road.voided(), vec![road.unreturned]);
    road.ends_under(grant.token).await;
}

#[tokio::test]
async fn reference_host_store_passes_the_host_store_chapter() {
    chapters::host_store(&Shared::reference(InMemoryHostStore::new()))
        .await
        .expect("the reference host store must satisfy the host store chapter");
}

#[tokio::test]
async fn reference_host_store_passes_with_a_host_sized_lease() {
    let timing = FenceTiming::try_new(Duration::from_secs(2), Duration::from_secs(6))
        .expect("a two second interval with a six second lease is valid");
    chapters::host_store(&Shared::reference(InMemoryHostStore::with_fence_timing(
        timing,
    )))
    .await
    .expect("the reference host store must satisfy the chapter with a host sized lease");
}

#[tokio::test]
async fn fence_blind_store_fails_the_host_store_chapter() {
    let failure = chapters::host_store(&Canary::factory(Breaks::Fencing))
        .await
        .expect_err("a store that ignores fence tokens must fail");
    assert_eq!(failure.chapter(), "host_store");
    // The kill row retries an unlanded batch under the superseded token
    // first, before the stale fence row.
    assert_eq!(failure.step(), "kill");
}

#[tokio::test]
async fn store_splitting_a_batch_fails_the_host_store_chapter() {
    let failure = chapters::host_store(&Canary::factory(Breaks::Atomicity))
        .await
        .expect_err("a store that applies a batch one scope at a time must fail");
    assert_eq!(failure.chapter(), "host_store");
    assert_eq!(failure.step(), "kill");
}

#[tokio::test]
async fn store_landing_two_batches_for_one_version_fails_the_host_store_chapter() {
    let failure = chapters::host_store(&Canary::factory(Breaks::VersionChain))
        .await
        .expect_err("a store that lands two batches for one version must fail");
    assert_eq!(failure.chapter(), "host_store");
    assert_eq!(failure.step(), "same_version_twice");
}

#[tokio::test]
async fn store_answering_a_takeover_with_an_earlier_token_fails_the_host_store_chapter() {
    let failure = chapters::host_store(&Canary::factory(Breaks::TokenOrder))
        .await
        .expect_err(
            "a store whose takeover answers no higher token than an earlier grant must fail",
        );
    assert_eq!(failure.chapter(), "host_store");
    assert_eq!(failure.step(), "token_order");
}

#[tokio::test]
async fn store_showing_an_earlier_batch_only_after_an_acquire_fails_the_host_store_chapter() {
    let failure = chapters::host_store(&Canary::factory(Breaks::LateVisibility))
        .await
        .expect_err(
            "a store that shows a batch it ordered before an acquire only after the acquire \
             returned must fail",
        );
    assert_eq!(failure.chapter(), "host_store");
    assert_eq!(failure.step(), "an_acquire_decides_the_cut");
}

#[tokio::test]
async fn store_keeping_a_listing_across_acquires_fails_the_host_store_chapter() {
    let factory = StaleRelistFactory {
        memory: Arc::new(InMemoryHostStore::new()),
    };
    let failure = chapters::host_store(&factory).await.expect_err(
        "a store whose handle serves the listing it made before another writer committed must \
         fail",
    );
    assert_eq!(failure.chapter(), "host_store");
    assert_eq!(failure.step(), "reacquire_lists_another_writers_commits");
}

// The canary passes every other row: the chapter runs its rows in order and
// this one last.
#[tokio::test]
async fn store_acknowledging_a_superseded_token_fails_only_the_commit_fence_row() {
    let failure = chapters::host_store(&Canary::factory(Breaks::CommitFence))
        .await
        .expect_err("a store that answers Ok to a commit under a superseded token must fail");
    assert_eq!(failure.chapter(), "host_store");
    assert_eq!(failure.step(), "a_superseded_token_is_refused_at_commit");
}

#[tokio::test]
async fn store_listing_its_load_conflicts_per_scope_passes_the_host_store_chapter() {
    chapters::host_store(&LoadConflicting::factory(true))
        .await
        .expect(
            "a store that loads two batches for one version as a typed conflict and lists the \
             scope per scope must satisfy the host store chapter",
        );
}

#[tokio::test]
async fn store_failing_the_page_of_a_conflicted_scope_fails_the_host_store_chapter() {
    let failure = chapters::host_store(&LoadConflicting::factory(false))
        .await
        .expect_err(
            "a store that fails a whole listing page for a scope that loads as a typed conflict \
             must fail",
        );
    assert_eq!(failure.chapter(), "host_store");
    assert_eq!(failure.step(), "a_conflicted_scope_is_listed_typed");
}

// A store that lists a conflicted scope typed and fails its head load, but
// serves one batch's rows of it, would let Core fold the rows of a scope
// whose conflict arose after the open's listing instead of quarantining it:
// the conflict row reads the scope's rows too.
#[tokio::test]
async fn store_serving_the_rows_of_a_conflicted_scope_fails_the_host_store_chapter() {
    let failure = chapters::host_store(&LoadConflicting::serving_rows())
        .await
        .expect_err(
            "a store that serves the rows of a scope whose head loads as a typed conflict must \
             fail",
        );
    assert_eq!(failure.chapter(), "host_store");
    assert_eq!(failure.step(), "a_conflicted_scope_is_listed_typed");
}

fn scope(name: &str) -> ScopeRef {
    ScopeRef::new(
        ScopeKind::Session,
        ScopeName::try_new(name).expect("valid name"),
    )
}

fn create(scope: &ScopeRef, rows: &[&str]) -> ScopeUpdate {
    ScopeUpdate {
        scope: scope.clone(),
        previous: None,
        next: ScopeVersion::FIRST,
        head: Some(b"head".to_vec()),
        append: rows
            .iter()
            .map(|row| Row::try_new(row.as_bytes().to_vec()).expect("small row"))
            .collect(),
        truncate_after: None,
        drop_before: None,
        delete: false,
    }
}

fn batch(id: &str, token: FenceToken, updates: Vec<ScopeUpdate>) -> CommitBatch {
    CommitBatch::try_new(CommitId::try_new(id).expect("valid id"), token, updates)
        .expect("valid batch")
}

#[tokio::test]
async fn reference_host_store_leases() {
    let store = InMemoryHostStore::new();
    let first = store
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("an empty realm grants");
    assert_eq!(first.token, FenceToken::new(1));
    assert_eq!(first.superseded_lease, Duration::ZERO);

    let lease = FenceTiming::default().lease();
    assert_eq!(
        store.acquire_fence(AcquireMode::Exclusive).await,
        Err(HostStoreError::Held {
            holder: first.token,
            remaining: lease,
        })
    );
    store.advance_clock(
        lease
            .checked_sub(Duration::from_secs(1))
            .expect("the default lease is longer than one second"),
    );
    assert_eq!(
        store.acquire_fence(AcquireMode::Exclusive).await,
        Err(HostStoreError::Held {
            holder: first.token,
            remaining: Duration::from_secs(1),
        })
    );
    store
        .renew_fence(first.token)
        .await
        .expect("the holder renews");
    let second = store
        .acquire_fence(AcquireMode::Takeover)
        .await
        .expect("a takeover always grants");
    assert_eq!(second.token, FenceToken::new(2));
    assert_eq!(second.superseded_lease, lease);
    assert_eq!(
        store.renew_fence(first.token).await,
        Err(HostStoreError::FencedOut {
            current: second.token
        })
    );
    store.lapse_fence_leases();
    let third = store
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("a lapsed lease does not hold the fence");
    assert_eq!(third.token, FenceToken::new(3));
    assert_eq!(third.superseded_lease, Duration::ZERO);
    assert!(matches!(
        store.renew_fence(FenceToken::new(9)).await,
        Err(HostStoreError::Invalid(_))
    ));
}

// Unrun until the candidate's validation.
// A renew of the current token after its lease lapsed: nothing superseded
// the token, so the store accepts the renew and the lease is live again.
// Stopping such a writer is Core's rule, not the store's: its self-fence
// window (`SelfFenceWindow`) closed before the lease lapsed, and a renew
// does not reopen it; only a fresh fenced acquire does.
#[tokio::test]
async fn reference_host_store_accepts_a_lapsed_current_token_renew() {
    let store = InMemoryHostStore::new();
    let grant = store
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("an empty realm grants");
    store.lapse_fence_leases();
    assert_eq!(
        store.renew_fence(grant.token).await,
        Ok(()),
        "the store accepts a renew of the current token after its lease lapsed"
    );
    assert_eq!(
        store.acquire_fence(AcquireMode::Exclusive).await,
        Err(HostStoreError::Held {
            holder: grant.token,
            remaining: FenceTiming::default().lease(),
        }),
        "the accepted renew made the holder's lease live again"
    );
}

#[tokio::test]
async fn reference_host_store_leases_follow_the_host_timing() {
    let timing =
        FenceTiming::try_new(Duration::from_secs(2), Duration::from_secs(6)).expect("valid timing");
    let store = InMemoryHostStore::with_fence_timing(timing);
    assert_eq!(store.fence_timing(), timing);
    let grant = store
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("an empty realm grants");
    assert_eq!(
        store.acquire_fence(AcquireMode::Exclusive).await,
        Err(HostStoreError::Held {
            holder: grant.token,
            remaining: Duration::from_secs(6),
        })
    );
}

#[tokio::test]
async fn reference_host_store_reads_an_outside_clock() {
    let now = Arc::new(Mutex::new(Duration::ZERO));
    let read = Arc::clone(&now);
    let store = InMemoryHostStore::with_clock(FenceTiming::default(), move || {
        *read.lock().unwrap_or_else(PoisonError::into_inner)
    });
    store
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("an empty realm grants");
    *now.lock().unwrap_or_else(PoisonError::into_inner) = FenceTiming::default().lease();
    let grant = store
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("the lease ran out on the outside clock");
    assert_eq!(grant.superseded_lease, Duration::ZERO);
}

#[tokio::test]
async fn reference_host_store_refuses_writer_rule_breaks() {
    let store = InMemoryHostStore::new();
    let token = store
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("an empty realm grants")
        .token;
    let s = scope("s");
    store
        .commit(&batch("c1", token, vec![create(&s, &["r0", "r1"])]))
        .await
        .expect("a create commits");

    // A landed commit id answers Ok again, and is refused with other updates.
    store
        .commit(&batch("c1", token, vec![create(&s, &["r0", "r1"])]))
        .await
        .expect("a retry of a landed batch answers Ok");
    assert!(matches!(
        store
            .commit(&batch("c1", token, vec![create(&s, &["other"])]))
            .await,
        Err(HostStoreError::Invalid(_))
    ));
    assert_eq!(
        store
            .read_rows(&s, RowIndex::new(0), 10)
            .await
            .expect("rows read")
            .len(),
        2
    );

    // A stale previous version is a typed conflict.
    let stale = ScopeUpdate {
        previous: None,
        ..create(&s, &[])
    };
    assert_eq!(
        store.commit(&batch("c2", token, vec![stale])).await,
        Err(HostStoreError::Conflict {
            scope: s.clone(),
            current: Some(ScopeVersion::FIRST),
        })
    );

    // A truncate below the first visible row is refused, and nothing of
    // its batch applies.
    let drop_first_row = ScopeUpdate {
        scope: s.clone(),
        previous: Some(ScopeVersion::FIRST),
        next: ScopeVersion::new(2),
        head: None,
        append: Vec::new(),
        truncate_after: None,
        drop_before: Some(RowIndex::new(1)),
        delete: false,
    };
    store
        .commit(&batch("c3", token, vec![drop_first_row]))
        .await
        .expect("a drop commits");
    let below = ScopeUpdate {
        scope: s.clone(),
        previous: Some(ScopeVersion::new(2)),
        next: ScopeVersion::new(3),
        head: Some(b"moved".to_vec()),
        append: Vec::new(),
        truncate_after: Some(RowIndex::new(0)),
        drop_before: None,
        delete: false,
    };
    assert!(matches!(
        store.commit(&batch("c4", token, vec![below])).await,
        Err(HostStoreError::Invalid(_))
    ));
    let head = store
        .load_head(&s)
        .await
        .expect("head loads")
        .expect("scope exists");
    assert_eq!(head.version, ScopeVersion::new(2));
    assert_eq!(head.head, b"head".to_vec());

    // A deleted name is never created again.
    let delete = ScopeUpdate {
        scope: s.clone(),
        previous: Some(ScopeVersion::new(2)),
        next: ScopeVersion::new(3),
        head: None,
        append: Vec::new(),
        truncate_after: None,
        drop_before: None,
        delete: true,
    };
    store
        .commit(&batch("c5", token, vec![delete]))
        .await
        .expect("a delete commits");
    assert_eq!(store.load_head(&s).await, Ok(None));
    assert!(matches!(
        store
            .commit(&batch("c6", token, vec![create(&s, &[])]))
            .await,
        Err(HostStoreError::Invalid(_))
    ));
}

#[test]
fn fence_timing_bounds() {
    let timing = FenceTiming::default();
    assert_eq!(timing.renew_interval(), Duration::from_secs(10));
    assert_eq!(timing.lease(), Duration::from_secs(30));
    assert_eq!(timing.self_fence_window(), Duration::from_secs(20));
    let secs = Duration::from_secs;
    assert!(FenceTiming::try_new(Duration::from_millis(500), secs(3)).is_err());
    assert!(FenceTiming::try_new(secs(2), secs(5)).is_err());
    assert!(FenceTiming::try_new(secs(10), secs(2 * 60 * 60)).is_err());
    let host = FenceTiming::try_new(secs(2), secs(6)).expect("three intervals is enough");
    assert_eq!(host.self_fence_window(), secs(4));
}

/// A Core that resumes exactly as the contract says, or (`recalls_model`)
/// one that calls the model again for a round whose calls were committed.
/// Over a store with fence leases (`fence_leases`) or one whose sessions
/// are hosted under cross-process claims; `race_requeues` plays a
/// compaction race the way the chapter's first draft expected (the input
/// runs again as a new run), which no store meets now; `race_abandons`
/// settles a fence takeover race's run with its input abandoned instead of
/// consumed.
struct ScriptedCore {
    recalls_model: bool,
    fence_leases: bool,
    race_requeues: bool,
    race_abandons: bool,
    run_id: Mutex<Option<RunId>>,
}

impl ScriptedCore {
    fn new(recalls_model: bool) -> Self {
        Self {
            recalls_model,
            fence_leases: true,
            race_requeues: false,
            race_abandons: false,
            run_id: Mutex::new(None),
        }
    }

    /// The contract Core over a store whose sessions are hosted under
    /// cross-process claims.
    fn over_hosted_sessions() -> Self {
        Self {
            fence_leases: false,
            ..Self::new(false)
        }
    }

    /// A Core that requeues a raced run's input.
    fn requeuing_the_raced_input(fence_leases: bool) -> Self {
        Self {
            fence_leases,
            race_requeues: true,
            ..Self::new(false)
        }
    }

    /// A Core whose fence takeover settles the raced run with its input
    /// abandoned.
    fn abandoning_the_raced_input() -> Self {
        Self {
            race_abandons: true,
            ..Self::new(false)
        }
    }

    fn calls(plan: &LongRunPlan, round: u64) -> Vec<String> {
        if round + 1 >= plan.rounds {
            return Vec::new();
        }
        (0..plan.calls_per_round)
            .map(|index| call_id(round, index))
            .collect()
    }

    /// The arguments the scripted model gives a call, the same each time
    /// the model is asked for its round.
    fn arguments(call: &str) -> Box<RawValue> {
        RawValue::from_string(format!("{{\"call\":\"{call}\"}}")).expect("valid json")
    }

    fn key(run_id: &RunId, round: u64, call: String) -> ToolCallDedupeKey {
        let arguments = Self::arguments(&call);
        ToolCallDedupeKey::new(run_id.clone(), round, call, "scripted_tool", &arguments)
            .expect("valid arguments")
    }

    fn kill(&self, plan: &LongRunPlan) -> KilledRun {
        let run_id = RunId::new();
        *self.run_id.lock().unwrap_or_else(PoisonError::into_inner) = Some(run_id.clone());
        // Over hosted sessions the race's writer is refused and the run
        // finishes in its first incarnation.
        let finished_first =
            plan.kill_point == KillPoint::RebaseRace && !self.fence_leases && !self.race_requeues;
        let last_round = if finished_first {
            plan.rounds
        } else {
            plan.kill_round
        };
        let mut dispatched: Vec<ToolCallDedupeKey> = (0..last_round)
            .flat_map(|round| {
                Self::calls(plan, round)
                    .into_iter()
                    .map(move |call| (round, call))
            })
            .map(|(round, call)| Self::key(&run_id, round, call))
            .collect();
        if matches!(
            plan.kill_point,
            KillPoint::DuringTools
                | KillPoint::DuringUnrepeatableTool(_)
                | KillPoint::DuringCallbackTools
        ) {
            dispatched.push(Self::key(
                &run_id,
                plan.kill_round,
                call_id(plan.kill_round, 0),
            ));
        }
        KilledRun { run_id, dispatched }
    }

    fn settled_report(&self) -> RestartReport {
        RestartReport {
            resumed: None,
            waited_out_lease: self.fence_leases,
            runs: Vec::new(),
            model_call_rounds: Vec::new(),
            dispatched: Vec::new(),
            interrupted: Vec::new(),
            transcript_rounds: Vec::new(),
            transcript_results: Vec::new(),
            receipts: 0,
            other_writer_messages: 0,
            other_writer: None,
            interrupted_notices: 0,
            other_writer_follows_interrupted_notice: false,
            inputs_settled: true,
            inputs_consumed: true,
        }
    }

    /// The restart after a compaction race the contract Core played.
    fn race_report(&self, plan: &LongRunPlan) -> RestartReport {
        if self.fence_leases {
            // The takeover settled the committed rounds as interrupted.
            let committed: Vec<u64> = (0..plan.kill_round).collect();
            RestartReport {
                transcript_results: committed
                    .iter()
                    .flat_map(|round| Self::calls(plan, *round))
                    .collect(),
                transcript_rounds: committed,
                receipts: 1,
                other_writer_messages: 1,
                other_writer: Some(OtherWriterOutcome::Committed),
                interrupted_notices: 1,
                other_writer_follows_interrupted_notice: true,
                inputs_consumed: !self.race_abandons,
                ..self.settled_report()
            }
        } else {
            // The refused writer left the run to finish.
            let first_transcript_round = plan.compactions.last().unwrap_or(0);
            let rounds: Vec<u64> = (first_transcript_round..plan.rounds).collect();
            RestartReport {
                transcript_results: rounds
                    .iter()
                    .flat_map(|round| Self::calls(plan, *round))
                    .collect(),
                transcript_rounds: rounds,
                receipts: 1,
                other_writer: Some(OtherWriterOutcome::ServedElsewhere),
                ..self.settled_report()
            }
        }
    }

    fn restart_report(&self, plan: &LongRunPlan) -> RestartReport {
        if matches!(
            plan.before_resume,
            BeforeResume::Stop | BeforeResume::Retire
        ) {
            return self.settled_report();
        }
        let race = plan.kill_point == KillPoint::RebaseRace;
        if race && !self.race_requeues {
            return self.race_report(plan);
        }
        let killed_run = self
            .run_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .unwrap_or_default();
        let kill_round = plan.kill_round;
        let resumed_run = resumes(plan);
        let tools_pending = resumed_run
            && !matches!(
                plan.kill_point,
                KillPoint::ModelCall | KillPoint::RebaseRace
            )
            && takes_first_commit(plan, kill_round);
        let input_run = if resumed_run {
            killed_run
        } else {
            RunId::new()
        };
        let mut runs = vec![input_run.clone()];
        if plan.before_resume == BeforeResume::QueueInput {
            runs.push(RunId::new());
        }
        let first_round = if resumed_run { kill_round } else { 0 };
        let first_model_round = if tools_pending && !self.recalls_model {
            kill_round + 1
        } else {
            first_round
        };
        let interrupted = (tools_pending
            && matches!(plan.kill_point, KillPoint::DuringUnrepeatableTool(_)))
        .then(|| call_id(kill_round, 0));
        let dispatched = (first_round..plan.rounds)
            .flat_map(|round| {
                Self::calls(plan, round)
                    .into_iter()
                    .map(move |call| (round, call))
            })
            .filter(|(_, call)| interrupted.as_ref() != Some(call))
            .map(|(round, call)| Self::key(&input_run, round, call))
            .collect();
        let first_transcript_round = plan.compactions.last().unwrap_or(0);
        let transcript_rounds: Vec<u64> = (first_transcript_round..plan.rounds).collect();
        let transcript_results = transcript_rounds
            .iter()
            .flat_map(|round| Self::calls(plan, *round))
            .collect();
        let resumed = resumed_run.then(|| {
            if tools_pending {
                ResumedRun {
                    run_id: input_run.clone(),
                    round: kill_round,
                    resume_point: ResumePointKind::ToolsPending,
                }
            } else {
                ResumedRun {
                    run_id: input_run.clone(),
                    round: kill_round.saturating_sub(1),
                    resume_point: ResumePointKind::AwaitingModel,
                }
            }
        });
        RestartReport {
            resumed,
            waited_out_lease: self.fence_leases,
            runs,
            model_call_rounds: (first_model_round..plan.rounds).collect(),
            dispatched,
            interrupted: interrupted.into_iter().collect(),
            transcript_rounds,
            transcript_results,
            receipts: 1,
            other_writer_messages: usize::from(race),
            other_writer: race.then_some(OtherWriterOutcome::Committed),
            interrupted_notices: 0,
            other_writer_follows_interrupted_notice: false,
            inputs_settled: true,
            inputs_consumed: true,
        }
    }
}

#[async_trait]
impl LongRunHarness for ScriptedCore {
    fn fence_leases(&self) -> bool {
        self.fence_leases
    }

    async fn run_and_kill(&self, plan: &LongRunPlan) -> Result<KilledRun, ConformanceFailure> {
        Ok(self.kill(plan))
    }

    async fn restart(&self, plan: &LongRunPlan) -> Result<RestartReport, ConformanceFailure> {
        Ok(self.restart_report(plan))
    }
}

#[async_trait]
impl DurableWorkerHarness for ScriptedCore {
    fn fence_leases(&self) -> bool {
        self.fence_leases
    }

    async fn spawn_and_kill(&self, plan: &LongRunPlan) -> Result<KilledWorker, ConformanceFailure> {
        Ok(KilledWorker {
            identity: "worker".to_string(),
            session: "worker-session".to_string(),
            run: self.kill(plan),
        })
    }

    async fn restart(
        &self,
        plan: &LongRunPlan,
        gate: ResumeGate,
    ) -> Result<RestartedWorker, ConformanceFailure> {
        let refused = gate == ResumeGate::Superseded;
        let report = match gate {
            ResumeGate::Superseded => self.settled_report(),
            // The gate could not decide: the run stays open for the next
            // start, nothing of it runs and nothing of it ends.
            ResumeGate::Unavailable => RestartReport {
                inputs_settled: false,
                inputs_consumed: false,
                ..self.settled_report()
            },
            _ => self.restart_report(plan),
        };
        Ok(RestartedWorker {
            identity: "worker".to_string(),
            session: "worker-session".to_string(),
            refused,
            report,
        })
    }
}

#[tokio::test]
async fn long_run_chapter_accepts_a_core_that_resumes_as_the_contract_says() {
    chapters::long_run(&ScriptedCore::new(false))
        .await
        .expect("a contract Core passes the long run chapter");
    chapters::compacted_long_run(&ScriptedCore::new(false))
        .await
        .expect("a contract Core passes the compacted long run chapter");
    chapters::durable_worker(&ScriptedCore::new(false))
        .await
        .expect("a contract Core passes the durable worker chapter");
}

/// The compaction race over a store whose sessions are hosted under
/// cross-process claims: the writer is refused and the run finishes.
#[tokio::test]
async fn compacted_long_run_chapter_accepts_a_core_over_hosted_sessions() {
    chapters::compacted_long_run(&ScriptedCore::over_hosted_sessions())
        .await
        .expect("a contract Core over hosted sessions passes the compacted long run chapter");
}

/// Requeuing a raced run's input runs its committed rounds' tool calls
/// again: the race rows of both store kinds refuse it.
#[tokio::test]
async fn compacted_long_run_chapter_refuses_a_core_that_requeues_the_raced_input() {
    for (fence_leases, step) in [
        (
            true,
            "compaction_racing_a_fence_takeover_settles_the_run_as_interrupted",
        ),
        (
            false,
            "compaction_racing_the_sessions_host_refuses_the_writer",
        ),
    ] {
        let failure =
            chapters::compacted_long_run(&ScriptedCore::requeuing_the_raced_input(fence_leases))
                .await
                .expect_err("requeuing the raced input must fail the race row");
        assert_eq!(failure.chapter(), "compacted_long_run");
        assert_eq!(failure.step(), step);
    }
}

/// A fence takeover that settles the raced run with its input abandoned
/// leaves the input settled but not consumed: the fence race row refuses it.
#[tokio::test]
async fn compacted_long_run_chapter_refuses_a_core_that_abandons_the_raced_input() {
    let failure = chapters::compacted_long_run(&ScriptedCore::abandoning_the_raced_input())
        .await
        .expect_err("abandoning the raced input must fail the fence race row");
    assert_eq!(failure.chapter(), "compacted_long_run");
    assert_eq!(
        failure.step(),
        "compaction_racing_a_fence_takeover_settles_the_run_as_interrupted"
    );
}

#[tokio::test]
async fn long_run_chapter_refuses_a_core_that_calls_the_model_again() {
    let failure = chapters::long_run(&ScriptedCore::new(true))
        .await
        .expect_err("calling the model again for a committed round must fail");
    assert_eq!(failure.chapter(), "long_run");
    assert_eq!(failure.step(), "first_round_tools");
}

#[test]
fn first_commit_rule() {
    let plain = LongRunPlan {
        rounds: 5,
        calls_per_round: 2,
        kill_round: 3,
        kill_point: KillPoint::DuringTools,
        compactions: RoundSet::EMPTY.with(3),
        image_rounds: RoundSet::EMPTY,
        before_resume: BeforeResume::Nothing,
    };
    // Every tool round takes its first commit, round 0, the round after a
    // compaction and a callback batch included.
    assert!(takes_first_commit(&plain, 0));
    assert!(takes_first_commit(&plain, 3));
    assert!(takes_first_commit(
        &LongRunPlan {
            kill_point: KillPoint::DuringCallbackTools,
            ..plain
        },
        3
    ));
    // A round whose assistant message carries an image takes none.
    let image = LongRunPlan {
        image_rounds: RoundSet::EMPTY.with(3),
        ..plain
    };
    assert!(!takes_first_commit(&image, 3));
    assert!(takes_first_commit(&image, 2));
    // Round 0 resumes after its first commit; a kill during its model call,
    // a round 0 image round and a compaction race requeue.
    assert!(resumes(&plain));
    let first_round = LongRunPlan {
        kill_round: 0,
        ..plain
    };
    assert!(resumes(&first_round));
    assert!(!resumes(&LongRunPlan {
        kill_point: KillPoint::ModelCall,
        ..first_round
    }));
    assert!(!resumes(&LongRunPlan {
        image_rounds: RoundSet::EMPTY.with(0),
        ..first_round
    }));
    assert!(!resumes(&LongRunPlan {
        kill_point: KillPoint::RebaseRace,
        ..plain
    }));
}

#[test]
fn round_sets() {
    let set = RoundSet::EMPTY.with(2).with(6).with(4);
    assert!(set.contains(2) && set.contains(4) && set.contains(6));
    assert!(!set.contains(3) && !set.contains(64));
    assert_eq!(set.last(), Some(6));
    assert_eq!(set.len(), 3);
    assert!(RoundSet::EMPTY.is_empty() && RoundSet::EMPTY.last().is_none());
    assert_eq!(RoundSet::EMPTY.with(64), RoundSet::EMPTY);
}
