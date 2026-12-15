//! An in-memory host store for the adapters' tests. It meets every
//! obligation at commit: a stale previous version answers `Conflict`, a
//! lower fence token `FencedOut`, a repeated commit id lands once, and a
//! deleted name is refused if created again. Faults are injected per call.

#[cfg(all(test, feature = "sqlite-store"))]
mod finite_routing_persistence;

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meerkat_core::host_store::{
    AcquireMode, CommitBatch, CommitId, FenceGrant, FenceTiming, FenceToken, HeadPage, HostStore,
    HostStoreError, MAX_COMMIT_ID_BYTES, Row, RowIndex, ScopeConflict, ScopeHead, ScopeKind,
    ScopeName, ScopeRef, ScopeVersion, SessionDocumentLayout, VersionedHead,
};
use tokio::time::Instant;

#[derive(Debug, Clone)]
pub(crate) struct StoredScope {
    pub(crate) version: ScopeVersion,
    pub(crate) commit_id: CommitId,
    pub(crate) head: Vec<u8>,
    pub(crate) start: u64,
    pub(crate) rows: BTreeMap<u64, Vec<u8>>,
    pub(crate) end: u64,
}

/// One call the host answered or refused, with the scope it named (a
/// listing names its kind); a commit names its batch's commit id and the
/// instant it arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HostCall {
    AcquireFence,
    RenewFence,
    LoadHead { kind: ScopeKind, name: String },
    ListHeads { kind: ScopeKind },
    ReadRows { kind: ScopeKind, name: String },
    Commit { commit_id: String, at: Instant },
}

/// One visible scope as a row reads it, without copying its rows: its
/// name, its head, its first visible row, the index its next row takes, and
/// the length of each visible row by index.
#[derive(Debug, Clone)]
pub(crate) struct ScopeWindow {
    pub(crate) name: String,
    pub(crate) head: Vec<u8>,
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) row_lens: BTreeMap<u64, usize>,
}

#[derive(Debug, Default)]
struct HostState {
    token: u64,
    lease_until: Option<Instant>,
    scopes: BTreeMap<(ScopeKind, String), StoredScope>,
    deleted: HashSet<(ScopeKind, String)>,
    landed: HashSet<String>,
    commits: u64,
    /// The head and row bytes of every batch that landed, together.
    committed_bytes: u64,
    /// Scopes the host loads as a typed conflict.
    conflicts: BTreeMap<(ScopeKind, String), ConflictedScope>,
}

/// A scope the host loads as a typed conflict: two batches hold one of its
/// versions (a superseded writer's late batch, folded at that version), so
/// every load of it answers `Conflict` naming that version, as a store that
/// meets obligation 4 at load does. A listing reports it per scope
/// (`HeadPage::conflicts`).
#[derive(Debug, Clone)]
pub(crate) struct ConflictedScope {
    pub(crate) version: ScopeVersion,
    pub(crate) commit_ids: Vec<CommitId>,
    /// The conflict arose after the listing the rows make: listings still
    /// show the scope's head, and only its loads answer the conflict.
    pub(crate) after_listing: bool,
}

/// Faults the next calls meet.
#[derive(Debug, Default)]
pub(crate) struct Faults {
    /// Commits that apply and then answer `Indeterminate`.
    pub(crate) indeterminate_after_apply: u32,
    /// Commits that answer `Indeterminate` without applying, before any
    /// other commit fault: a call that failed after it was sent, of a batch
    /// that never reached the store.
    pub(crate) indeterminate_without_apply: u32,
    /// Commits that answer `Unavailable` without applying.
    pub(crate) unavailable: u32,
    /// Commits that answer `Conflict` without applying.
    pub(crate) conflict: u32,
    /// Renews that answer `Unavailable`.
    pub(crate) renew_unavailable: u32,
    /// Renews that never answer: the realm's renew timeout gives up on
    /// them.
    pub(crate) renew_hang: u32,
    /// Acquires that answer `Unavailable`.
    pub(crate) acquire_unavailable: u32,
    /// Acquires that never answer and grant nothing: the realm's acquire
    /// timeout gives up on them.
    pub(crate) acquire_hang: u32,
    /// The next acquire of this mode never answers, and the host grants it
    /// on its own this long after it arrived, as the store decides it then:
    /// a store that completes a request its caller gave up on (the realm's
    /// acquire timeout dropped the call before the grant). The grant's answer
    /// reaches nobody.
    pub(crate) acquire_granted_late: Option<(AcquireMode, Duration)>,
    /// `Held` answers name their remaining lease rounded down to a
    /// multiple of this unit: a store that keeps its lease accounting in
    /// whole units (an integer TTL, a seconds column).
    pub(crate) held_remaining_floor: Option<Duration>,
    /// `Held` answers name this remaining lease instead: a store that
    /// answers outside the contract (a remaining lease beyond any lease).
    pub(crate) held_remaining_override: Option<Duration>,
    /// How long every acquire takes to answer: the host decides when the
    /// call arrives, and the answer reaches the caller this much later, as
    /// over a slow network.
    pub(crate) acquire_delay: Option<Duration>,
    /// Grants that answer the token they superseded, which holds the fence
    /// again, instead of a new one: a store that broke its token order.
    pub(crate) grant_reuses_token: u32,
    /// Head loads that answer `Unavailable`.
    pub(crate) load_head_unavailable: u32,
    /// The next head read meets the test here twice, on arrival and when
    /// the test lets it observe the store. Further reads pass through.
    pub(crate) load_head_gate: Option<Arc<tokio::sync::Barrier>>,
    /// Retries of a batch that already landed that answer `Unavailable`
    /// instead of `Ok`.
    pub(crate) landed_retry_unavailable: u32,
    /// How long every renew takes before it answers.
    pub(crate) renew_delay: Option<Duration>,
    /// How long the next listing call takes before it answers (once).
    pub(crate) list_delay: Option<Duration>,
    /// How long every listing call takes before it answers, a page of each
    /// kind alike: a store whose listing is slow.
    pub(crate) list_delay_each: Option<Duration>,
    /// Listing calls that answer `Unavailable` without listing anything.
    pub(crate) list_unavailable: u32,
    /// The most heads every listing call answers, whatever limit it was
    /// asked for: a store whose pages are shorter than Core's.
    pub(crate) list_page_cap: Option<usize>,
    /// How long every row read of a session scope takes before it answers.
    /// The reads waiting meanwhile are counted ([`TestHost::session_read_peak`]).
    pub(crate) session_read_delay: Option<Duration>,
    /// Row reads of the session scopes whose host name starts with this
    /// prefix wait this long (instead of `session_read_delay`) and then answer
    /// `Unavailable`.
    pub(crate) failing_session_reads: Option<(String, Duration)>,
}

/// The test host store.
#[derive(Debug)]
pub(crate) struct TestHost {
    /// Shared with the grants the host makes on its own after their caller
    /// gave up ([`Faults::acquire_granted_late`]).
    state: Arc<Mutex<HostState>>,
    timing: FenceTiming,
    pub(crate) faults: Mutex<Faults>,
    /// When set, every commit waits here until notified.
    pub(crate) commit_gate: Mutex<Option<std::sync::Arc<tokio::sync::Notify>>>,
    /// Commits that started, counted before they wait at the gate.
    pub(crate) commits_started: std::sync::atomic::AtomicU64,
    /// When set, every row read of a session scope waits here until
    /// notified: the read of a session's body, and the fold of its rows.
    pub(crate) session_read_gate: Mutex<Option<std::sync::Arc<tokio::sync::Notify>>>,
    /// Row reads of session scopes that started, counted before they wait
    /// at the gate.
    pub(crate) session_reads_started: std::sync::atomic::AtomicU64,
    /// Reads of the host's scopes: head loads, head listings and row reads.
    reads: std::sync::atomic::AtomicU64,
    /// The bytes of the rows `read_rows` answered, together.
    rows_read_bytes: std::sync::atomic::AtomicU64,
    /// Row reads of session scopes waiting at `Faults::session_read_delay`
    /// now, and the most that waited at once.
    session_reads_waiting: std::sync::atomic::AtomicUsize,
    session_reads_peak: std::sync::atomic::AtomicUsize,
    /// Every call, in order, until a row takes them.
    calls: Mutex<Vec<HostCall>>,
    /// Whether the host declares segmented session documents
    /// ([`TestHost::declare_segmented_documents`]).
    segmented_documents: std::sync::atomic::AtomicBool,
}

/// One row read waiting at its delay, counted until it is dropped (answered
/// or abandoned).
struct WaitingRead<'a>(&'a std::sync::atomic::AtomicUsize);

impl<'a> WaitingRead<'a> {
    fn enter(
        waiting: &'a std::sync::atomic::AtomicUsize,
        peak: &std::sync::atomic::AtomicUsize,
    ) -> Self {
        let now = waiting.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        peak.fetch_max(now, std::sync::atomic::Ordering::AcqRel);
        Self(waiting)
    }
}

impl Drop for WaitingRead<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

impl TestHost {
    pub(crate) fn new() -> Self {
        Self::with_timing(FenceTiming::default())
    }

    pub(crate) fn with_timing(timing: FenceTiming) -> Self {
        Self {
            state: Arc::new(Mutex::new(HostState::default())),
            timing,
            faults: Mutex::new(Faults::default()),
            commit_gate: Mutex::new(None),
            commits_started: std::sync::atomic::AtomicU64::new(0),
            session_read_gate: Mutex::new(None),
            session_reads_started: std::sync::atomic::AtomicU64::new(0),
            reads: std::sync::atomic::AtomicU64::new(0),
            rows_read_bytes: std::sync::atomic::AtomicU64::new(0),
            session_reads_waiting: std::sync::atomic::AtomicUsize::new(0),
            session_reads_peak: std::sync::atomic::AtomicUsize::new(0),
            calls: Mutex::new(Vec::new()),
            segmented_documents: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// From the next open on, the host declares the layout a row names for
    /// its session documents: segmented, or whole again.
    pub(crate) fn declare_segmented_documents(&self, segmented: bool) {
        self.segmented_documents
            .store(segmented, std::sync::atomic::Ordering::Release);
    }

    fn state(&self) -> std::sync::MutexGuard<'_, HostState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn faults(&self) -> std::sync::MutexGuard<'_, Faults> {
        self.faults
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn count_read(&self) {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    fn record(&self, call: HostCall) {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(call);
    }

    /// Every call recorded since the last take, in order.
    pub(crate) fn take_calls(&self) -> Vec<HostCall> {
        std::mem::take(
            &mut *self
                .calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// How many visible scopes of `kind` the host holds.
    pub(crate) fn scope_count(&self, kind: ScopeKind) -> usize {
        self.state()
            .scopes
            .keys()
            .filter(|(scope_kind, _)| *scope_kind == kind)
            .count()
    }

    /// The first visible scope of `kind`, by name, whose name starts with
    /// `prefix`.
    pub(crate) fn window_of(&self, kind: ScopeKind, prefix: &str) -> Option<ScopeWindow> {
        let state = self.state();
        state
            .scopes
            .iter()
            .find(|((scope_kind, name), _)| *scope_kind == kind && name.starts_with(prefix))
            .map(|((_, name), stored)| ScopeWindow {
                name: name.clone(),
                head: stored.head.clone(),
                start: stored.start,
                end: stored.end,
                row_lens: stored
                    .rows
                    .iter()
                    .map(|(index, row)| (*index, row.len()))
                    .collect(),
            })
    }

    /// The visible row `index` of the scope of `kind` named `name`.
    pub(crate) fn row_at(&self, kind: ScopeKind, name: &str, index: u64) -> Option<Vec<u8>> {
        self.state()
            .scopes
            .get(&(kind, name.to_string()))
            .and_then(|stored| stored.rows.get(&index).cloned())
    }

    /// How many reads of the host's scopes (head loads, head listings and
    /// row reads) the host answered or refused.
    pub(crate) fn read_count(&self) -> u64 {
        self.reads.load(std::sync::atomic::Ordering::Acquire)
    }

    /// The bytes of every row the host answered to a row read, together:
    /// what a load took from the host's rows, chunk rows included.
    pub(crate) fn rows_read_bytes(&self) -> u64 {
        self.rows_read_bytes
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Change the rows of the one visible scope of `kind` whose name starts
    /// with `prefix`, behind Core's back: `alter` gets each visible row by
    /// its index and may rewrite it. The scope's version and head stay as
    /// they are, as after a fault inside the store. Answers the scope's
    /// name, or `None` when no scope, or more than one, matches.
    pub(crate) fn alter_rows(
        &self,
        kind: ScopeKind,
        prefix: &str,
        mut alter: impl FnMut(u64, &mut Vec<u8>),
    ) -> Option<String> {
        let mut state = self.state();
        let matching: Vec<String> = state
            .scopes
            .keys()
            .filter(|(scope_kind, name)| *scope_kind == kind && name.starts_with(prefix))
            .map(|(_, name)| name.clone())
            .collect();
        let [name] = matching.as_slice() else {
            return None;
        };
        let stored = state.scopes.get_mut(&(kind, name.clone()))?;
        for (index, row) in &mut stored.rows {
            alter(*index, row);
        }
        Some(name.clone())
    }

    /// The most row reads of session scopes that waited at
    /// `Faults::session_read_delay` at once.
    pub(crate) fn session_read_peak(&self) -> usize {
        self.session_reads_peak
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// End the current holder's lease now (a crashed writer's lease ran
    /// out), so an exclusive acquire succeeds.
    pub(crate) fn expire_lease(&self) {
        self.state().lease_until = None;
    }

    /// Make the only visible scope of `kind` whose name starts with `prefix`
    /// load as a typed conflict at its version: a superseded writer's late
    /// batch was folded at that version beside the batch that wrote it. Its
    /// conflicting batches are the one the scope shows and `late-<name>`.
    /// Answers the scope's name, or `None` unless exactly one scope matches.
    pub(crate) fn conflict_scope(&self, kind: ScopeKind, prefix: &str) -> Option<String> {
        self.mark_conflicted(kind, prefix, false)
    }

    /// [`Self::conflict_scope`] for a conflict that arises after the listing
    /// the row makes next: that listing shows the scope's head, and its loads
    /// answer the conflict.
    pub(crate) fn conflict_scope_after_listing(
        &self,
        kind: ScopeKind,
        prefix: &str,
    ) -> Option<String> {
        self.mark_conflicted(kind, prefix, true)
    }

    fn mark_conflicted(
        &self,
        kind: ScopeKind,
        prefix: &str,
        after_listing: bool,
    ) -> Option<String> {
        let mut state = self.state();
        let mut matching = state
            .scopes
            .iter()
            .filter(|((scope_kind, name), _)| *scope_kind == kind && name.starts_with(prefix));
        let ((_, name), stored) = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        let name = name.clone();
        let mut commit_ids = vec![stored.commit_id.clone(), late_commit_id(&name)?];
        commit_ids.sort();
        let version = stored.version;
        state.conflicts.insert(
            (kind, name.clone()),
            ConflictedScope {
                version,
                commit_ids,
                after_listing,
            },
        );
        Some(name)
    }

    /// Make the deleted incarnation `name` of `kind` load as a typed conflict
    /// at `version`: a superseded writer's late batch landed on it after the
    /// batch that deleted it, at the version that batch deleted.
    pub(crate) fn conflict_deleted(&self, kind: ScopeKind, name: &str, version: ScopeVersion) {
        let late = CommitId::try_new(format!("late-{name}")).ok();
        self.state().conflicts.insert(
            (kind, name.to_string()),
            ConflictedScope {
                version,
                commit_ids: late.into_iter().collect(),
                after_listing: false,
            },
        );
    }

    /// List the conflict of `name` with these commit ids from now on: the
    /// same conflict, with its ids in another order, or with none.
    pub(crate) fn set_conflict_ids(&self, kind: ScopeKind, name: &str, ids: &[&str]) {
        if let Some(conflicted) = self.state().conflicts.get_mut(&(kind, name.to_string())) {
            conflicted.commit_ids = ids
                .iter()
                .filter_map(|id| CommitId::try_new(*id).ok())
                .collect();
        }
    }

    /// The conflict of `name` is repaired in the store: a visible scope is
    /// listed among the heads again, and a deleted incarnation is in neither
    /// list.
    pub(crate) fn repair_conflict(&self, kind: ScopeKind, name: &str) {
        self.state().conflicts.remove(&(kind, name.to_string()));
    }

    /// Replace the head of the only visible scope of `kind` whose name starts
    /// with `prefix` by bytes no head format decodes. Answers its name, or
    /// `None` unless exactly one scope matches.
    pub(crate) fn corrupt_head(&self, kind: ScopeKind, prefix: &str) -> Option<String> {
        let mut state = self.state();
        let matching: Vec<String> = state
            .scopes
            .keys()
            .filter(|(scope_kind, name)| *scope_kind == kind && name.starts_with(prefix))
            .map(|(_, name)| name.clone())
            .collect();
        let [name] = matching.as_slice() else {
            return None;
        };
        let stored = state.scopes.get_mut(&(kind, name.clone()))?;
        stored.head = b"not a head".to_vec();
        Some(name.clone())
    }

    /// The typed conflict a load of `scope` answers, when the host holds it
    /// conflicted.
    fn conflict_of(&self, scope: &ScopeRef) -> Option<HostStoreError> {
        self.state()
            .conflicts
            .get(&(scope.kind, scope.name.as_str().to_string()))
            .map(|conflicted| HostStoreError::Conflict {
                scope: scope.clone(),
                current: Some(conflicted.version),
            })
    }

    /// Every visible scope of a kind, by name.
    pub(crate) fn scopes_of(&self, kind: ScopeKind) -> BTreeMap<String, StoredScope> {
        self.state()
            .scopes
            .iter()
            .filter(|((scope_kind, _), _)| *scope_kind == kind)
            .map(|((_, name), scope)| (name.clone(), scope.clone()))
            .collect()
    }

    /// How many batches landed.
    pub(crate) fn commit_count(&self) -> u64 {
        self.state().commits
    }

    /// The head and row bytes of every batch that landed, together: what
    /// the host received and kept.
    pub(crate) fn committed_bytes(&self) -> u64 {
        self.state().committed_bytes
    }

    /// The highest token the host acquired.
    pub(crate) fn token(&self) -> u64 {
        self.state().token
    }

    /// An acquire's answer, decided when the call arrives.
    fn decide_acquire(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        decide_acquire(&self.state, self.timing, mode)
    }

    /// `answer` as the store answers it: a `Held` answer's remaining lease
    /// rounded down ([`Faults::held_remaining_floor`]) or replaced
    /// ([`Faults::held_remaining_override`]).
    fn held_remaining_as_answered(
        &self,
        answer: Result<FenceGrant, HostStoreError>,
    ) -> Result<FenceGrant, HostStoreError> {
        let Err(HostStoreError::Held { holder, remaining }) = answer else {
            return answer;
        };
        let (floor, replaced) = {
            let faults = self.faults();
            (faults.held_remaining_floor, faults.held_remaining_override)
        };
        let remaining = match (replaced, floor) {
            (Some(replaced), _) => replaced,
            (None, Some(unit)) if !unit.is_zero() => {
                let units = remaining.as_nanos() / unit.as_nanos();
                unit * u32::try_from(units).unwrap_or(u32::MAX)
            }
            _ => remaining,
        };
        Err(HostStoreError::Held { holder, remaining })
    }

    /// [`Self::decide_acquire`], except that a grant answers the token it
    /// superseded, which holds the fence again with a fresh lease.
    fn decide_acquire_reusing_token(
        &self,
        mode: AcquireMode,
    ) -> Result<FenceGrant, HostStoreError> {
        let grant = self.decide_acquire(mode)?;
        let mut state = self.state();
        state.token -= 1;
        Ok(FenceGrant {
            token: FenceToken::new(state.token),
            ..grant
        })
    }
}

/// The id of the late batch a row folds beside `name`'s own: `late-<name>`.
/// A chunk of a session's runtime can have a name longer than a commit id
/// may be; its late batch is then named by the name's tail, which is where a
/// chunk's name differs from its neighbours'.
fn late_commit_id(name: &str) -> Option<CommitId> {
    const PREFIX: &str = "late-";
    let room = MAX_COMMIT_ID_BYTES - PREFIX.len();
    let start = name
        .char_indices()
        .map(|(index, _)| index)
        .find(|index| name.len() - index <= room)
        .unwrap_or(name.len());
    CommitId::try_new(format!("{PREFIX}{}", &name[start..])).ok()
}

/// An acquire's answer, decided now: a live holder answers an exclusive
/// acquire `Held`; otherwise the host grants the next token and records its
/// lease from now.
fn decide_acquire(
    state: &Mutex<HostState>,
    timing: FenceTiming,
    mode: AcquireMode,
) -> Result<FenceGrant, HostStoreError> {
    let now = Instant::now();
    let mut state = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let remaining = state
        .lease_until
        .filter(|until| *until > now)
        .map(|until| until - now);
    if let Some(remaining) = remaining
        && mode == AcquireMode::Exclusive
    {
        return Err(HostStoreError::Held {
            holder: FenceToken::new(state.token),
            remaining,
        });
    }
    state.token += 1;
    state.lease_until = Some(now + timing.lease());
    Ok(FenceGrant {
        token: FenceToken::new(state.token),
        superseded_lease: remaining.unwrap_or(Duration::ZERO),
    })
}

#[async_trait]
impl HostStore for TestHost {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        self.record(HostCall::AcquireFence);
        let (delay, hang, granted_late) = {
            let mut faults = self.faults();
            if faults.acquire_unavailable > 0 {
                faults.acquire_unavailable -= 1;
                return Err(HostStoreError::Unavailable("injected".into()));
            }
            let granted_late = match faults.acquire_granted_late {
                Some((late_mode, after)) if late_mode == mode => {
                    faults.acquire_granted_late = None;
                    Some(after)
                }
                _ => None,
            };
            let hang = granted_late.is_none() && faults.acquire_hang > 0;
            if hang {
                faults.acquire_hang -= 1;
            }
            (faults.acquire_delay, hang, granted_late)
        };
        if let Some(after) = granted_late {
            // The store goes on with the request on its own: it grants it
            // later, and its answer reaches nobody.
            let state = Arc::clone(&self.state);
            let timing = self.timing;
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                let _late = decide_acquire(&state, timing, mode);
            });
            std::future::pending::<()>().await;
        }
        if hang {
            std::future::pending::<()>().await;
        }
        let reuse = self.faults().grant_reuses_token > 0;
        let answer = if reuse {
            self.decide_acquire_reusing_token(mode)
        } else {
            self.decide_acquire(mode)
        };
        if reuse && answer.is_ok() {
            self.faults().grant_reuses_token -= 1;
        }
        let answer = self.held_remaining_as_answered(answer);
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        answer
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        self.record(HostCall::RenewFence);
        let (delay, hang) = {
            let mut faults = self.faults();
            if faults.renew_unavailable > 0 {
                faults.renew_unavailable -= 1;
                return Err(HostStoreError::Unavailable("injected".into()));
            }
            let hang = faults.renew_hang > 0;
            if hang {
                faults.renew_hang -= 1;
            }
            (faults.renew_delay, hang)
        };
        if hang {
            std::future::pending::<()>().await;
        }
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        let mut state = self.state();
        if token.get() != state.token {
            return Err(HostStoreError::FencedOut {
                current: FenceToken::new(state.token),
            });
        }
        state.lease_until = Some(Instant::now() + self.timing.lease());
        Ok(())
    }

    fn fence_timing(&self) -> FenceTiming {
        self.timing
    }

    fn session_document_layout(&self) -> SessionDocumentLayout {
        if self
            .segmented_documents
            .load(std::sync::atomic::Ordering::Acquire)
        {
            SessionDocumentLayout::Segmented
        } else {
            SessionDocumentLayout::Whole
        }
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        self.count_read();
        self.record(HostCall::LoadHead {
            kind: scope.kind,
            name: scope.name.as_str().to_string(),
        });
        let gate = {
            let mut faults = self.faults();
            if faults.load_head_unavailable > 0 {
                faults.load_head_unavailable -= 1;
                return Err(HostStoreError::Unavailable("injected".into()));
            }
            faults.load_head_gate.take()
        };
        if let Some(gate) = gate {
            gate.wait().await;
            gate.wait().await;
        }
        if let Some(conflict) = self.conflict_of(scope) {
            return Err(conflict);
        }
        Ok(self
            .state()
            .scopes
            .get(&(scope.kind, scope.name.as_str().to_string()))
            .map(|stored| VersionedHead {
                version: stored.version,
                commit_id: stored.commit_id.clone(),
                head: stored.head.clone(),
            }))
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        self.count_read();
        self.record(HostCall::ListHeads { kind });
        let (delay, cap, each) = {
            let mut faults = self.faults();
            if faults.list_unavailable > 0 {
                faults.list_unavailable -= 1;
                return Err(HostStoreError::Unavailable("injected".into()));
            }
            (
                faults.list_delay.take(),
                faults.list_page_cap,
                faults.list_delay_each,
            )
        };
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        if let Some(each) = each {
            tokio::time::sleep(each).await;
        }
        let limit = cap.map_or(limit, |cap| limit.min(cap));
        let state = self.state();
        // Every name of the kind after `after`, in name order: a visible
        // scope, or a conflicted one (a deleted incarnation a late batch
        // landed on included). A conflicted name is reported per scope,
        // never as a head and never by failing the page, unless its conflict
        // arose after this listing.
        let names: std::collections::BTreeSet<&String> = state
            .scopes
            .keys()
            .chain(state.conflicts.keys())
            .filter(|(scope_kind, name)| {
                *scope_kind == kind && after.is_none_or(|after| name.as_str() > after.as_str())
            })
            .map(|(_, name)| name)
            .collect();
        let mut heads = Vec::new();
        let mut conflicts = Vec::new();
        let mut last: Option<String> = None;
        let mut more = false;
        for name in names {
            if heads.len() + conflicts.len() == limit {
                more = true;
                break;
            }
            let key = (kind, name.clone());
            match state.conflicts.get(&key) {
                Some(conflicted) if !conflicted.after_listing => {
                    conflicts.push(ScopeConflict::new(
                        ScopeName::try_new(name.clone())?,
                        conflicted.version,
                        conflicted.commit_ids.clone(),
                    ));
                }
                _ => {
                    let Some(stored) = state.scopes.get(&key) else {
                        continue;
                    };
                    heads.push(ScopeHead {
                        name: ScopeName::try_new(name.clone())?,
                        head: VersionedHead {
                            version: stored.version,
                            commit_id: stored.commit_id.clone(),
                            head: stored.head.clone(),
                        },
                    });
                }
            }
            last = Some(name.clone());
        }
        let next = if more {
            last.map(ScopeName::try_new).transpose()?
        } else {
            None
        };
        Ok(HeadPage::new(heads, next).with_conflicts(conflicts))
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        self.count_read();
        self.record(HostCall::ReadRows {
            kind: scope.kind,
            name: scope.name.as_str().to_string(),
        });
        if let Some(conflict) = self.conflict_of(scope) {
            return Err(conflict);
        }
        if scope.kind == ScopeKind::Session {
            self.session_reads_started
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            let gate = self
                .session_read_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            if let Some(gate) = gate {
                gate.notified().await;
            }
            let (delay, failing) = {
                let faults = self.faults();
                let failing = faults
                    .failing_session_reads
                    .as_ref()
                    .filter(|(prefix, _)| scope.name.as_str().starts_with(prefix.as_str()))
                    .map(|(_, delay)| *delay);
                (faults.session_read_delay, failing)
            };
            if let Some(delay) = failing {
                tokio::time::sleep(delay).await;
                return Err(HostStoreError::Unavailable("injected".into()));
            }
            if let Some(delay) = delay {
                let _waiting =
                    WaitingRead::enter(&self.session_reads_waiting, &self.session_reads_peak);
                tokio::time::sleep(delay).await;
            }
        }
        let state = self.state();
        let Some(stored) = state
            .scopes
            .get(&(scope.kind, scope.name.as_str().to_string()))
        else {
            return Ok(Vec::new());
        };
        if from.get() < stored.start {
            return Err(HostStoreError::Invalid(format!(
                "{scope}: row {from} was dropped"
            )));
        }
        let rows: Vec<Row> = stored
            .rows
            .range(from.get()..)
            .take(limit)
            .map(|(_, row)| Row::try_new(row.clone()))
            .collect::<Result<_, _>>()?;
        self.rows_read_bytes.fetch_add(
            rows.iter().map(|row| row.len() as u64).sum(),
            std::sync::atomic::Ordering::AcqRel,
        );
        Ok(rows)
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        self.record(HostCall::Commit {
            commit_id: batch.commit_id().as_str().to_string(),
            at: Instant::now(),
        });
        self.commits_started
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let gate = self
            .commit_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        let indeterminate = {
            let mut faults = self.faults();
            if faults.indeterminate_without_apply > 0 {
                faults.indeterminate_without_apply -= 1;
                return Err(HostStoreError::Indeterminate(
                    "injected, not applied".into(),
                ));
            }
            if faults.unavailable > 0 {
                faults.unavailable -= 1;
                return Err(HostStoreError::Unavailable("injected".into()));
            }
            if faults.conflict > 0 {
                faults.conflict -= 1;
                let scope = batch
                    .updates()
                    .first()
                    .map(|update| update.scope.clone())
                    .ok_or_else(|| HostStoreError::Invalid("empty".into()))?;
                return Err(HostStoreError::Conflict {
                    scope,
                    current: None,
                });
            }
            if faults.indeterminate_after_apply > 0 {
                faults.indeterminate_after_apply -= 1;
                true
            } else {
                false
            }
        };
        let mut state = self.state();
        if state.landed.contains(batch.commit_id().as_str()) {
            let mut faults = self.faults();
            if faults.landed_retry_unavailable > 0 {
                faults.landed_retry_unavailable -= 1;
                return Err(HostStoreError::Unavailable("injected".into()));
            }
            return Ok(());
        }
        if batch.fence().get() < state.token {
            return Err(HostStoreError::FencedOut {
                current: FenceToken::new(state.token),
            });
        }
        // Check every update first: all or nothing.
        for update in batch.updates() {
            let key = (update.scope.kind, update.scope.name.as_str().to_string());
            let current = state.scopes.get(&key).map(|stored| stored.version);
            if current != update.previous {
                return Err(HostStoreError::Conflict {
                    scope: update.scope.clone(),
                    current,
                });
            }
            if update.previous.is_none() && state.deleted.contains(&key) {
                return Err(HostStoreError::Invalid(format!(
                    "{} was deleted and is created again",
                    update.scope
                )));
            }
        }
        for update in batch.updates() {
            let key = (update.scope.kind, update.scope.name.as_str().to_string());
            if update.delete {
                state.scopes.remove(&key);
                state.deleted.insert(key);
                continue;
            }
            let stored = state.scopes.entry(key).or_insert_with(|| StoredScope {
                version: update.next,
                commit_id: batch.commit_id().clone(),
                head: Vec::new(),
                start: 0,
                rows: BTreeMap::new(),
                end: 0,
            });
            if let Some(truncate) = update.truncate_after {
                stored.rows.retain(|index, _| *index < truncate.get());
                stored.end = stored.end.min(truncate.get());
            }
            if let Some(drop_before) = update.drop_before {
                stored.rows.retain(|index, _| *index >= drop_before.get());
                stored.start = stored.start.max(drop_before.get());
            }
            for row in &update.append {
                stored.rows.insert(stored.end, row.as_bytes().to_vec());
                stored.end += 1;
            }
            if let Some(head) = &update.head {
                stored.head = head.clone();
            }
            stored.version = update.next;
            stored.commit_id = batch.commit_id().clone();
        }
        state.landed.insert(batch.commit_id().as_str().to_string());
        state.commits += 1;
        state.committed_bytes += batch.payload_bytes() as u64;
        if indeterminate {
            return Err(HostStoreError::Indeterminate("injected after apply".into()));
        }
        Ok(())
    }
}
