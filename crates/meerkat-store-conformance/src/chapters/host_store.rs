//! Host store chapter: the obligations of `meerkat_core::host_store`,
//! checked through the six operations only.
//!
//! Every [`HostStoreFactory::open`] handle stands for one process. A row
//! kills a process by dropping its handle, with any commit it has in flight,
//! and opens another over the same realm. A process that stopped acquires
//! the fence again on its own handle, as Core's writer does after a failed
//! renew, and one row drops such an acquire part way first, as Core drops
//! one at its timeout. Where the contract lets a store meet an obligation
//! either by refusing at commit or by resolving at load, the rows accept
//! both; a commit under a superseded token must be refused at commit
//! (obligation 5), and a scope that loads as a typed conflict must be listed
//! as one, per scope, never by failing its page (obligation 4).

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use meerkat_core::host_store::{
    AcquireMode, CommitBatch, CommitId, FenceToken, HostStore, HostStoreError, MAX_BATCH_BYTES,
    MAX_ROW_BYTES, Row, RowIndex, ScopeConflict, ScopeHead, ScopeKind, ScopeName, ScopeRef,
    ScopeUpdate, ScopeVersion, VersionedHead,
};

use crate::factory::{AcquireDrop, HostStoreFactory};
use crate::failure::{ConformanceFailure, Steps};

const CHAPTER: &str = "host_store";

/// A limit large enough to read every row any scope of this chapter holds.
const ALL_ROWS: usize = 1_000;

/// The most pages a listing may take before the row calls it endless.
const MAX_PAGES: usize = 64;

const V2: ScopeVersion = ScopeVersion::new(2);
const V3: ScopeVersion = ScopeVersion::new(3);

/// Host store chapter. Runs every row against one realm, in order; each row
/// that restarts the writer hands the next row the new one.
pub async fn host_store(factory: &dyn HostStoreFactory) -> Result<(), ConformanceFailure> {
    let mut chapter = Chapter {
        steps: Steps::chapter(CHAPTER),
        factory,
        minted: 0,
    };
    let writer = chapter.acquire_on_empty_realm().await?;
    reopen(&mut chapter, &writer).await?;
    let writer = token_order(&mut chapter, writer).await?;
    let writer = kill(&mut chapter, writer).await?;
    let writer = stale_fence(&mut chapter, writer).await?;
    let writer = a_writer_supersedes_its_own_token(&mut chapter, writer).await?;
    let writer = takeover_unknown_commit(&mut chapter, writer).await?;
    let writer = an_acquire_decides_the_cut(&mut chapter, writer).await?;
    same_version_twice(&mut chapter, &writer).await?;
    a_conflicted_scope_is_listed_typed(&mut chapter, &writer).await?;
    retry(&mut chapter, &writer).await?;
    rows_removal_listing(&mut chapter, &writer).await?;
    let writer = reacquire_lists_another_writers_commits(&mut chapter, writer).await?;
    let writer = an_acquire_dropped_part_way(&mut chapter, writer).await?;
    #[cfg(not(target_arch = "wasm32"))]
    independence(&mut chapter, &writer).await?;
    #[cfg(not(target_arch = "wasm32"))]
    stalled_commit_does_not_block(&mut chapter, &writer).await?;
    a_superseded_token_is_refused_at_commit(&mut chapter, writer).await
}

/// One writer process: a handle and the fence token it acquired.
struct Writer {
    store: Arc<dyn HostStore>,
    token: FenceToken,
}

struct Chapter<'a> {
    steps: Steps,
    factory: &'a dyn HostStoreFactory,
    minted: u64,
}

impl Chapter<'_> {
    /// A commit id unique in the realm: the step's name and a sequence number.
    fn mint(&mut self, step: &'static str) -> Result<CommitId, ConformanceFailure> {
        self.minted += 1;
        self.steps
            .wrap(step, CommitId::try_new(format!("{step}-{}", self.minted)))
    }

    /// Commit `updates` as one batch under `writer`'s token; it must land.
    async fn commit(
        &self,
        step: &'static str,
        writer: &Writer,
        commit_id: CommitId,
        updates: Vec<ScopeUpdate>,
    ) -> Result<(), ConformanceFailure> {
        let batch = batch(&self.steps, step, commit_id, writer, updates)?;
        self.steps.wrap(step, writer.store.commit(&batch).await)
    }

    async fn acquire_on_empty_realm(&self) -> Result<Writer, ConformanceFailure> {
        const STEP: &str = "acquire_on_empty_realm";
        let store = self.factory.open().await?;
        let grant = self
            .steps
            .wrap(STEP, store.acquire_fence(AcquireMode::Exclusive).await)?;
        self.steps.ensure(
            STEP,
            grant.superseded_lease.is_zero(),
            format!(
                "an acquire on an empty realm supersedes no lease, got {:?}",
                grant.superseded_lease
            ),
        )?;
        Ok(Writer {
            store,
            token: grant.token,
        })
    }

    /// A new process takes the fence over from the holder of `previous`: its
    /// token is higher, and renewing `previous` answers `FencedOut` with it.
    async fn takeover(
        &self,
        step: &'static str,
        previous: FenceToken,
    ) -> Result<Writer, ConformanceFailure> {
        let store = self.factory.open().await?;
        let grant = self
            .steps
            .wrap(step, store.acquire_fence(AcquireMode::Takeover).await)?;
        self.steps.ensure(
            step,
            grant.token > previous,
            format!(
                "a takeover must answer a token above {previous}, got {}",
                grant.token
            ),
        )?;
        let renewed = store.renew_fence(previous).await;
        self.steps.ensure(
            step,
            renewed
                == Err(HostStoreError::FencedOut {
                    current: grant.token,
                }),
            format!(
                "renewing token {previous} after the takeover must answer FencedOut with token {}, got {renewed:?}",
                grant.token
            ),
        )?;
        Ok(Writer {
            store,
            token: grant.token,
        })
    }
}

fn scope_ref(
    steps: &Steps,
    step: &'static str,
    kind: ScopeKind,
    name: &str,
) -> Result<ScopeRef, ConformanceFailure> {
    Ok(ScopeRef::new(
        kind,
        steps.wrap(step, ScopeName::try_new(name))?,
    ))
}

fn rows(steps: &Steps, step: &'static str, items: &[&str]) -> Result<Vec<Row>, ConformanceFailure> {
    items
        .iter()
        .map(|item| steps.wrap(step, Row::try_new(item.as_bytes().to_vec())))
        .collect()
}

fn rows_are(read: &[Row], expected: &[&str]) -> bool {
    read.len() == expected.len()
        && read
            .iter()
            .zip(expected)
            .all(|(row, item)| row.as_bytes() == item.as_bytes())
}

fn batch(
    steps: &Steps,
    step: &'static str,
    commit_id: CommitId,
    writer: &Writer,
    updates: Vec<ScopeUpdate>,
) -> Result<CommitBatch, ConformanceFailure> {
    steps.wrap(step, CommitBatch::try_new(commit_id, writer.token, updates))
}

/// An update that moves `scope` from `previous` to the next version and
/// changes nothing else.
fn change(scope: &ScopeRef, previous: ScopeVersion) -> ScopeUpdate {
    ScopeUpdate {
        scope: scope.clone(),
        previous: Some(previous),
        next: ScopeVersion::new(previous.get().saturating_add(1)),
        head: None,
        append: Vec::new(),
        truncate_after: None,
        drop_before: None,
        delete: false,
    }
}

fn create(scope: &ScopeRef, head: &str, append: Vec<Row>) -> ScopeUpdate {
    ScopeUpdate {
        scope: scope.clone(),
        previous: None,
        next: ScopeVersion::FIRST,
        head: Some(head.as_bytes().to_vec()),
        append,
        truncate_after: None,
        drop_before: None,
        delete: false,
    }
}

fn update(
    scope: &ScopeRef,
    previous: ScopeVersion,
    head: Option<&str>,
    append: Vec<Row>,
) -> ScopeUpdate {
    ScopeUpdate {
        head: head.map(|head| head.as_bytes().to_vec()),
        append,
        ..change(scope, previous)
    }
}

/// What one scope shows: its visible head and its rows from index zero.
#[derive(Debug, PartialEq, Eq)]
struct Shown {
    head: Option<VersionedHead>,
    rows: Vec<Row>,
}

fn shown(version: ScopeVersion, commit_id: &CommitId, head: &str, rows: Vec<Row>) -> Shown {
    Shown {
        head: Some(VersionedHead {
            version,
            commit_id: commit_id.clone(),
            head: head.as_bytes().to_vec(),
        }),
        rows,
    }
}

async fn load_shown(
    steps: &Steps,
    step: &'static str,
    store: &dyn HostStore,
    scope: &ScopeRef,
) -> Result<Shown, ConformanceFailure> {
    let head = steps.wrap(step, store.load_head(scope).await)?;
    let rows = steps.wrap(
        step,
        store.read_rows(scope, RowIndex::new(0), ALL_ROWS).await,
    )?;
    Ok(Shown { head, rows })
}

async fn ensure_shows(
    steps: &Steps,
    step: &'static str,
    store: &dyn HostStore,
    scope: &ScopeRef,
    expected: &Shown,
    what: &str,
) -> Result<(), ConformanceFailure> {
    let now = load_shown(steps, step, store, scope).await?;
    steps.ensure(
        step,
        now == *expected,
        format!("{what}: {scope} must show {expected:?}, shows {now:?}"),
    )
}

/// A future that wakes itself and answers `Pending` once: a portable yield
/// to the executor between two polls of a call.
#[derive(Default)]
struct YieldOnce {
    yielded: bool,
}

impl Future for YieldOnce {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.yielded {
            Poll::Ready(())
        } else {
            self.yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

/// Poll a call at most `polls` times with the task's own context, so a real
/// store makes progress, yielding once between polls. Answers the outcome if
/// the call finished, and leaves it unfinished otherwise.
async fn poll_up_to<F>(pending: &mut Pin<Box<F>>, polls: usize) -> Option<F::Output>
where
    F: Future + ?Sized,
{
    for poll in 0..polls {
        if poll > 0 {
            YieldOnce::default().await;
        }
        let outcome = std::future::poll_fn(|cx| match pending.as_mut().poll(cx) {
            Poll::Ready(outcome) => Poll::Ready(Some(outcome)),
            Poll::Pending => Poll::Ready(None),
        })
        .await;
        if outcome.is_some() {
            return outcome;
        }
    }
    None
}

/// Drive a call as far as `point` says, with the task's own context, so a
/// real store makes progress. Answers the outcome if the call finished
/// before its drop point, and leaves it unfinished otherwise.
async fn poll_until<F>(pending: &mut Pin<Box<F>>, point: AcquireDrop) -> Option<F::Output>
where
    F: Future + ?Sized,
{
    match point {
        AcquireDrop::FirstWait => poll_up_to(pending, 1).await,
        AcquireDrop::AfterWakes(wakes) => {
            // Each `Pending` answered here hands the task back until the
            // call wakes it: the next poll comes after one wake.
            let mut left = wakes;
            std::future::poll_fn(|cx| match pending.as_mut().poll(cx) {
                Poll::Ready(outcome) => Poll::Ready(Some(outcome)),
                Poll::Pending if left == 0 => Poll::Ready(None),
                Poll::Pending => {
                    left -= 1;
                    Poll::Pending
                }
            })
            .await
        }
        #[cfg(not(target_arch = "wasm32"))]
        AcquireDrop::After(time) => tokio::time::timeout(time, pending.as_mut()).await.ok(),
    }
}

/// A new handle loads what an earlier one committed: heads, versions, commit
/// ids and rows; an absent scope loads nothing.
async fn reopen(chapter: &mut Chapter<'_>, writer: &Writer) -> Result<(), ConformanceFailure> {
    const STEP: &str = "reopen";
    let steps = chapter.steps;
    let a = scope_ref(&steps, STEP, ScopeKind::Session, "reopen-a")?;
    let b = scope_ref(&steps, STEP, ScopeKind::Mob, "reopen-b")?;
    let absent = scope_ref(&steps, STEP, ScopeKind::Session, "reopen-absent")?;
    let first = chapter.mint(STEP)?;
    let created = vec![
        create(&a, "a1", rows(&steps, STEP, &["a0"])?),
        create(&b, "b1", rows(&steps, STEP, &["b0", "b1"])?),
    ];
    chapter.commit(STEP, writer, first, created).await?;
    let second = chapter.mint(STEP)?;
    let updated = vec![
        update(
            &a,
            ScopeVersion::FIRST,
            Some("a2"),
            rows(&steps, STEP, &["a1"])?,
        ),
        update(
            &b,
            ScopeVersion::FIRST,
            Some("b2"),
            rows(&steps, STEP, &["b2"])?,
        ),
    ];
    chapter
        .commit(STEP, writer, second.clone(), updated)
        .await?;
    let reopened = chapter.factory.open().await?;
    let what = "a new handle loads what an earlier one committed";
    let a_shows = shown(V2, &second, "a2", rows(&steps, STEP, &["a0", "a1"])?);
    ensure_shows(&steps, STEP, reopened.as_ref(), &a, &a_shows, what).await?;
    let b_shows = shown(V2, &second, "b2", rows(&steps, STEP, &["b0", "b1", "b2"])?);
    ensure_shows(&steps, STEP, reopened.as_ref(), &b, &b_shows, what).await?;
    let nothing = Shown {
        head: None,
        rows: Vec::new(),
    };
    ensure_shows(
        &steps,
        STEP,
        reopened.as_ref(),
        &absent,
        &nothing,
        "a scope never created loads nothing",
    )
    .await
}

/// Every grant answers a token above every earlier grant of the realm,
/// whatever its mode and caller: a takeover of the holder's own recorded
/// lease through the handle that holds it (as Core's re-acquire after a
/// failed renew makes), the same again, and a takeover by a new process. A
/// grant at or below an earlier one would let two writers carry one token,
/// or a later writer a lower one; Core loses the realm when it meets one.
async fn token_order(
    chapter: &mut Chapter<'_>,
    writer: Writer,
) -> Result<Writer, ConformanceFailure> {
    const STEP: &str = "token_order";
    let steps = chapter.steps;
    let mut highest = writer.token;
    for round in ["first", "second"] {
        let grant = steps.wrap(
            STEP,
            writer.store.acquire_fence(AcquireMode::Takeover).await,
        )?;
        steps.ensure(
            STEP,
            grant.token > highest,
            format!(
                "the {round} takeover of the holder's own lease must answer a token above {highest}, got {}",
                grant.token
            ),
        )?;
        highest = grant.token;
    }
    drop(writer);
    chapter.takeover(STEP, highest).await
}

/// Where a writer dies relative to its commit.
#[derive(Debug, Clone, Copy)]
enum Cut {
    /// The commit future is never polled.
    Before,
    /// The commit future is polled this many times, then dropped.
    During(usize),
    /// The commit is awaited to its answer.
    After,
}

const CUTS: [Cut; 9] = [
    Cut::Before,
    Cut::During(1),
    Cut::During(2),
    Cut::During(3),
    Cut::During(5),
    Cut::During(8),
    Cut::During(13),
    Cut::During(34),
    Cut::After,
];

/// A writer dies before, during or after a batch over two scopes: the next
/// writer sees the batch in both scopes or in neither, an acknowledged batch
/// in both, and settles an unknown batch the way Core does.
async fn kill(chapter: &mut Chapter<'_>, mut writer: Writer) -> Result<Writer, ConformanceFailure> {
    const STEP: &str = "kill";
    let steps = chapter.steps;
    for (case, cut) in CUTS.into_iter().enumerate() {
        let s = scope_ref(&steps, STEP, ScopeKind::Session, &format!("kill-{case}-s"))?;
        let t = scope_ref(&steps, STEP, ScopeKind::Mob, &format!("kill-{case}-t"))?;
        let base_id = chapter.mint(STEP)?;
        let created = vec![
            create(&s, "base", rows(&steps, STEP, &["r0"])?),
            create(&t, "base", rows(&steps, STEP, &["r0"])?),
        ];
        chapter
            .commit(STEP, &writer, base_id.clone(), created)
            .await?;
        let k_id = chapter.mint(STEP)?;
        let k = batch(
            &steps,
            STEP,
            k_id.clone(),
            &writer,
            vec![
                update(
                    &s,
                    ScopeVersion::FIRST,
                    Some("k"),
                    rows(&steps, STEP, &["k0", "k1"])?,
                ),
                update(
                    &t,
                    ScopeVersion::FIRST,
                    Some("k"),
                    rows(&steps, STEP, &["k0"])?,
                ),
            ],
        )?;
        let answered = match cut {
            Cut::Before => {
                drop(writer.store.commit(&k));
                None
            }
            Cut::During(polls) => {
                let mut pending = writer.store.commit(&k);
                let answered = poll_up_to(&mut pending, polls).await;
                drop(pending);
                answered
            }
            Cut::After => Some(writer.store.commit(&k).await),
        };
        let previous = writer.token;
        drop(writer);
        let next = chapter.takeover(STEP, previous).await?;

        let base_s = shown(
            ScopeVersion::FIRST,
            &base_id,
            "base",
            rows(&steps, STEP, &["r0"])?,
        );
        let base_t = shown(
            ScopeVersion::FIRST,
            &base_id,
            "base",
            rows(&steps, STEP, &["r0"])?,
        );
        let k_s = shown(V2, &k_id, "k", rows(&steps, STEP, &["r0", "k0", "k1"])?);
        let k_t = shown(V2, &k_id, "k", rows(&steps, STEP, &["r0", "k0"])?);
        let now_s = load_shown(&steps, STEP, next.store.as_ref(), &s).await?;
        let now_t = load_shown(&steps, STEP, next.store.as_ref(), &t).await?;
        let landed = now_s == k_s && now_t == k_t;
        let kept = now_s == base_s && now_t == base_t;
        steps.ensure(
            STEP,
            landed || kept,
            format!(
                "{cut:?}: a batch shows in all its scopes or in none, and its rows once; {s} shows {now_s:?}, {t} shows {now_t:?}"
            ),
        )?;
        match &answered {
            Some(Ok(())) => steps.ensure(
                STEP,
                landed,
                format!("{cut:?}: an acknowledged batch survives its writer's death"),
            )?,
            Some(Err(HostStoreError::Indeterminate(_))) | None => {}
            Some(Err(error)) => steps.ensure(
                STEP,
                kept,
                format!("{cut:?}: a commit refused with {error} applies nothing"),
            )?,
        }
        let fresh_id = chapter.mint(STEP)?;
        if landed {
            let continued = vec![
                update(&s, V2, Some("fresh"), rows(&steps, STEP, &["f0"])?),
                update(&t, V2, Some("fresh"), rows(&steps, STEP, &["f0"])?),
            ];
            chapter
                .commit(STEP, &next, fresh_id.clone(), continued)
                .await?;
            let what = "the new writer continues from the landed batch";
            let s_shows = shown(
                V3,
                &fresh_id,
                "fresh",
                rows(&steps, STEP, &["r0", "k0", "k1", "f0"])?,
            );
            ensure_shows(&steps, STEP, next.store.as_ref(), &s, &s_shows, what).await?;
            let t_shows = shown(
                V3,
                &fresh_id,
                "fresh",
                rows(&steps, STEP, &["r0", "k0", "f0"])?,
            );
            ensure_shows(&steps, STEP, next.store.as_ref(), &t, &t_shows, what).await?;
        } else {
            let retried = next.store.commit(&k).await;
            let what = format!(
                "{cut:?}: retrying an unlanded batch under the superseded token must not make it visible (answered {retried:?})"
            );
            ensure_shows(&steps, STEP, next.store.as_ref(), &s, &base_s, &what).await?;
            ensure_shows(&steps, STEP, next.store.as_ref(), &t, &base_t, &what).await?;
            let settled = vec![
                update(
                    &s,
                    ScopeVersion::FIRST,
                    Some("fresh"),
                    rows(&steps, STEP, &["f0"])?,
                ),
                update(
                    &t,
                    ScopeVersion::FIRST,
                    Some("fresh"),
                    rows(&steps, STEP, &["f0"])?,
                ),
            ];
            chapter
                .commit(STEP, &next, fresh_id.clone(), settled)
                .await?;
            let what = "a fresh batch at the same version under the new token lands";
            let s_shows = shown(V2, &fresh_id, "fresh", rows(&steps, STEP, &["r0", "f0"])?);
            ensure_shows(&steps, STEP, next.store.as_ref(), &s, &s_shows, what).await?;
            let t_shows = shown(V2, &fresh_id, "fresh", rows(&steps, STEP, &["r0", "f0"])?);
            ensure_shows(&steps, STEP, next.store.as_ref(), &t, &t_shows, what).await?;
        }
        writer = next;
    }
    Ok(writer)
}

/// A superseded writer can neither keep the fence nor make a batch visible;
/// an exclusive acquire waits out a live holder's lease and no longer.
///
/// The row's first renew is the current holder's, which may have sat idle
/// past its lease during the rows before it. It must succeed: a lapsed
/// lease is no ground to refuse a renew, and no acquire is unfinished here.
/// A holder that stopped re-acquires instead of resuming on a renew, and
/// that rule is Core's, not the store's.
async fn stale_fence(chapter: &mut Chapter<'_>, a: Writer) -> Result<Writer, ConformanceFailure> {
    const STEP: &str = "stale_fence";
    let steps = chapter.steps;
    // The current holder renews, whether or not its lease lapsed meanwhile.
    steps.wrap(STEP, a.store.renew_fence(a.token).await)?;
    let f = scope_ref(&steps, STEP, ScopeKind::Session, "fence-f")?;
    let first_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            &a,
            first_id.clone(),
            vec![create(&f, "a1", Vec::new())],
        )
        .await?;
    let first = shown(ScopeVersion::FIRST, &first_id, "a1", Vec::new());

    let b_store = chapter.factory.open().await?;
    let held = b_store.acquire_fence(AcquireMode::Exclusive).await;
    steps.ensure(
        STEP,
        matches!(held, Err(HostStoreError::Held { holder, remaining }) if holder == a.token && !remaining.is_zero()),
        format!(
            "an exclusive acquire beside the live holder {} must answer Held by it with lease left, got {held:?}",
            a.token
        ),
    )?;
    let grant = steps.wrap(STEP, b_store.acquire_fence(AcquireMode::Takeover).await)?;
    steps.ensure(
        STEP,
        grant.token > a.token && !grant.superseded_lease.is_zero(),
        format!(
            "a takeover of the live holder {} must answer a higher token and the holder's remaining lease, got {grant:?}",
            a.token
        ),
    )?;
    let b = Writer {
        store: b_store,
        token: grant.token,
    };
    ensure_shows(
        &steps,
        STEP,
        b.store.as_ref(),
        &f,
        &first,
        "a load after an acquire shows every batch acknowledged before it",
    )
    .await?;
    let renewed = a.store.renew_fence(a.token).await;
    steps.ensure(
        STEP,
        renewed == Err(HostStoreError::FencedOut { current: b.token }),
        format!(
            "the superseded holder's renew must answer FencedOut with token {}, got {renewed:?}",
            b.token
        ),
    )?;

    let stale_id = chapter.mint(STEP)?;
    let stale = batch(
        &steps,
        STEP,
        stale_id,
        &a,
        vec![update(&f, ScopeVersion::FIRST, Some("a2"), Vec::new())],
    )?;
    let answered = a.store.commit(&stale).await;
    steps.ensure(
        STEP,
        matches!(answered, Ok(()) | Err(HostStoreError::FencedOut { .. })),
        format!("a commit under a superseded token must answer FencedOut or land invisibly (the chapter's last row requires the refusal), got {answered:?}"),
    )?;
    let witness = chapter.factory.open().await?;
    for store in [b.store.as_ref(), witness.as_ref()] {
        ensure_shows(
            &steps,
            STEP,
            store,
            &f,
            &first,
            "a batch under a superseded token never becomes visible",
        )
        .await?;
    }
    let b_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            &b,
            b_id.clone(),
            vec![update(&f, ScopeVersion::FIRST, Some("b2"), Vec::new())],
        )
        .await?;
    let second = shown(V2, &b_id, "b2", Vec::new());
    for store in [b.store.as_ref(), witness.as_ref()] {
        ensure_shows(
            &steps,
            STEP,
            store,
            &f,
            &second,
            "a lower token never beats a higher one at the same version",
        )
        .await?;
    }
    let again = a.store.commit(&stale).await;
    steps.ensure(
        STEP,
        matches!(
            again,
            Ok(()) | Err(HostStoreError::FencedOut { .. } | HostStoreError::Conflict { .. })
        ),
        format!(
            "a retry under a superseded token must be refused or land invisibly, got {again:?}"
        ),
    )?;
    for store in [b.store.as_ref(), witness.as_ref()] {
        ensure_shows(
            &steps,
            STEP,
            store,
            &f,
            &second,
            "a retried batch under a superseded token stays invisible",
        )
        .await?;
    }
    drop(a);

    // Renew right before the exclusive acquire, so that a compliant store
    // with a short lease, or slow calls since the takeover, still holds B.
    steps.wrap(STEP, b.store.renew_fence(b.token).await)?;
    let c_store = chapter.factory.open().await?;
    let held = c_store.acquire_fence(AcquireMode::Exclusive).await;
    steps.ensure(
        STEP,
        matches!(held, Err(HostStoreError::Held { holder, remaining }) if holder == b.token && !remaining.is_zero()),
        format!(
            "an exclusive acquire beside the live holder {} must answer Held by it, got {held:?}",
            b.token
        ),
    )?;
    chapter.factory.lapse_fence_leases().await?;
    let grant = steps.wrap(STEP, c_store.acquire_fence(AcquireMode::Exclusive).await)?;
    steps.ensure(
        STEP,
        grant.token > b.token && grant.superseded_lease.is_zero(),
        format!(
            "an exclusive acquire after every lease lapsed must answer a token above {} and supersede no lease, got {grant:?}",
            b.token
        ),
    )?;
    let renewed = b.store.renew_fence(b.token).await;
    steps.ensure(
        STEP,
        renewed
            == Err(HostStoreError::FencedOut {
                current: grant.token,
            }),
        format!(
            "the superseded holder's renew must answer FencedOut with token {}, got {renewed:?}",
            grant.token
        ),
    )?;
    drop(b);
    Ok(Writer {
        store: c_store,
        token: grant.token,
    })
}

/// A writer that acquires again on its own handle supersedes its own token:
/// a batch it built under the lower token and never landed does not become
/// visible afterwards, and what it landed before stays.
///
/// Core relies on this when a writer that stopped re-acquires: under its new
/// token it reads a scope's head once and takes the answer as final for the
/// batches it sent under the token before, without a restart.
async fn a_writer_supersedes_its_own_token(
    chapter: &mut Chapter<'_>,
    a: Writer,
) -> Result<Writer, ConformanceFailure> {
    const STEP: &str = "a_writer_supersedes_its_own_token";
    let steps = chapter.steps;
    steps.wrap(STEP, a.store.renew_fence(a.token).await)?;
    let f = scope_ref(&steps, STEP, ScopeKind::Session, "fence-own")?;
    let first_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            &a,
            first_id.clone(),
            vec![create(&f, "a1", Vec::new())],
        )
        .await?;
    let first = shown(ScopeVersion::FIRST, &first_id, "a1", Vec::new());
    // A batch under the token the writer holds, not sent yet.
    let unlanded_id = chapter.mint(STEP)?;
    let unlanded = batch(
        &steps,
        STEP,
        unlanded_id,
        &a,
        vec![update(&f, ScopeVersion::FIRST, Some("a2"), Vec::new())],
    )?;

    // The writer acquires again on the same handle, as a writer that stopped
    // does: exclusive first, then a takeover of its own recorded lease when
    // the store answers that its own token holds the fence.
    let acquired = a.store.acquire_fence(AcquireMode::Exclusive).await;
    steps.ensure(
        STEP,
        acquired.is_ok()
            || matches!(&acquired, Err(HostStoreError::Held { holder, .. }) if *holder == a.token),
        format!(
            "an exclusive acquire on the holder's own handle must be granted or answer Held by its own token {}, got {acquired:?}",
            a.token
        ),
    )?;
    let grant = match acquired {
        Ok(grant) => grant,
        Err(_) => steps.wrap(STEP, a.store.acquire_fence(AcquireMode::Takeover).await)?,
    };
    steps.ensure(
        STEP,
        grant.token > a.token,
        format!(
            "a writer's new acquire must answer a token above the one it held, {}, got {grant:?}",
            a.token
        ),
    )?;
    let renewed = a.store.renew_fence(a.token).await;
    steps.ensure(
        STEP,
        renewed
            == Err(HostStoreError::FencedOut {
                current: grant.token,
            }),
        format!(
            "a renew of the writer's own superseded token must answer FencedOut with token {}, got {renewed:?}",
            grant.token
        ),
    )?;
    let witness = chapter.factory.open().await?;
    for store in [a.store.as_ref(), witness.as_ref()] {
        ensure_shows(
            &steps,
            STEP,
            store,
            &f,
            &first,
            "a load after a writer's new acquire shows every batch it acknowledged before",
        )
        .await?;
    }

    // The batch under the lower token is sent only now, after the acquire.
    let answered = a.store.commit(&unlanded).await;
    steps.ensure(
        STEP,
        matches!(answered, Ok(()) | Err(HostStoreError::FencedOut { .. })),
        format!("a commit under the writer's own superseded token must answer FencedOut or land invisibly (the chapter's last row requires the refusal), got {answered:?}"),
    )?;
    for store in [a.store.as_ref(), witness.as_ref()] {
        ensure_shows(
            &steps,
            STEP,
            store,
            &f,
            &first,
            "a batch under a writer's own superseded token never becomes visible",
        )
        .await?;
    }
    let b = Writer {
        store: Arc::clone(&a.store),
        token: grant.token,
    };
    let b_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            &b,
            b_id.clone(),
            vec![update(&f, ScopeVersion::FIRST, Some("b2"), Vec::new())],
        )
        .await?;
    let second = shown(V2, &b_id, "b2", Vec::new());
    for store in [b.store.as_ref(), witness.as_ref()] {
        ensure_shows(
            &steps,
            STEP,
            store,
            &f,
            &second,
            "a writer's own lower token never beats its higher one at the same version",
        )
        .await?;
    }
    let again = a.store.commit(&unlanded).await;
    steps.ensure(
        STEP,
        matches!(
            again,
            Ok(()) | Err(HostStoreError::FencedOut { .. } | HostStoreError::Conflict { .. })
        ),
        format!(
            "a retry under the writer's own superseded token must be refused or land invisibly, got {again:?}"
        ),
    )?;
    for store in [b.store.as_ref(), witness.as_ref()] {
        ensure_shows(
            &steps,
            STEP,
            store,
            &f,
            &second,
            "a retried batch under a writer's own superseded token stays invisible",
        )
        .await?;
    }
    drop(a);
    Ok(b)
}

/// A takeover lands while the old writer's commit is in flight: the commit
/// shows wholly or never, the same to every load, and the new writer
/// continues from what it loads.
async fn takeover_unknown_commit(
    chapter: &mut Chapter<'_>,
    mut writer: Writer,
) -> Result<Writer, ConformanceFailure> {
    const STEP: &str = "takeover_unknown_commit";
    let steps = chapter.steps;
    for polls in [0_usize, 1, 3] {
        let u = scope_ref(
            &steps,
            STEP,
            ScopeKind::Session,
            &format!("unknown-{polls}"),
        )?;
        let base_id = chapter.mint(STEP)?;
        chapter
            .commit(
                STEP,
                &writer,
                base_id.clone(),
                vec![create(&u, "base", Vec::new())],
            )
            .await?;
        let unknown_id = chapter.mint(STEP)?;
        let unknown = batch(
            &steps,
            STEP,
            unknown_id.clone(),
            &writer,
            vec![update(
                &u,
                ScopeVersion::FIRST,
                Some("unknown"),
                rows(&steps, STEP, &["u0"])?,
            )],
        )?;
        let base = shown(ScopeVersion::FIRST, &base_id, "base", Vec::new());
        let landed = shown(V2, &unknown_id, "unknown", rows(&steps, STEP, &["u0"])?);

        let mut pending = writer.store.commit(&unknown);
        let early = poll_up_to(&mut pending, polls).await;
        let acknowledged_early = matches!(early, Some(Ok(())));
        let next = chapter.takeover(STEP, writer.token).await?;
        let answered = if let Some(answered) = early {
            drop(pending);
            answered
        } else {
            pending.await
        };
        drop(writer);

        let witness = chapter.factory.open().await?;
        let views = [
            load_shown(&steps, STEP, next.store.as_ref(), &u).await?,
            load_shown(&steps, STEP, next.store.as_ref(), &u).await?,
            load_shown(&steps, STEP, witness.as_ref(), &u).await?,
        ];
        steps.ensure(
            STEP,
            views.iter().all(|view| *view == views[0]),
            format!("{polls} polls: every load of {u} after the takeover agrees: {views:?}"),
        )?;
        let shows_unknown = views[0] == landed;
        steps.ensure(
            STEP,
            shows_unknown || views[0] == base,
            format!(
                "{polls} polls: {u} shows its base or the whole batch, shows {:?}",
                views[0]
            ),
        )?;
        steps.ensure(
            STEP,
            shows_unknown || !acknowledged_early,
            format!("{polls} polls: a batch acknowledged before the takeover stays visible"),
        )?;
        steps.ensure(
            STEP,
            !(shows_unknown && matches!(answered, Err(HostStoreError::FencedOut { .. }))),
            format!("{polls} polls: a batch answered FencedOut never shows"),
        )?;

        let next_id = chapter.mint(STEP)?;
        let (from, continued) = if shows_unknown {
            (
                V2,
                shown(V3, &next_id, "taken", rows(&steps, STEP, &["u0", "x0"])?),
            )
        } else {
            (
                ScopeVersion::FIRST,
                shown(V2, &next_id, "taken", rows(&steps, STEP, &["x0"])?),
            )
        };
        chapter
            .commit(
                STEP,
                &next,
                next_id,
                vec![update(
                    &u,
                    from,
                    Some("taken"),
                    rows(&steps, STEP, &["x0"])?,
                )],
            )
            .await?;
        ensure_shows(
            &steps,
            STEP,
            next.store.as_ref(),
            &u,
            &continued,
            "the new writer commits the next version of what it loads",
        )
        .await?;
        writer = next;
    }
    Ok(writer)
}

/// What a writer lists and loads of some scopes: the head the listing of
/// each scope's kind names for it, and what each load shows.
#[derive(Debug, PartialEq, Eq)]
struct CutView {
    listed: Vec<Option<VersionedHead>>,
    loaded: Vec<Shown>,
}

/// The full listing of each scope's kind, and a load of each scope.
async fn cut_view(
    steps: &Steps,
    step: &'static str,
    store: &dyn HostStore,
    scopes: &[&ScopeRef],
) -> Result<CutView, ConformanceFailure> {
    let mut listed = Vec::with_capacity(scopes.len());
    for scope in scopes {
        let heads = list_all(steps, step, store, scope.kind, ALL_ROWS)
            .await?
            .heads;
        listed.push(
            heads
                .into_iter()
                .find(|entry| entry.name == scope.name)
                .map(|entry| entry.head),
        );
    }
    let mut loaded = Vec::with_capacity(scopes.len());
    for scope in scopes {
        loaded.push(load_shown(steps, step, store, scope).await?);
    }
    Ok(CutView { listed, loaded })
}

/// An acquire decides which of the superseded writer's batches its holder
/// sees: what the new writer lists and loads right after its acquire
/// returned is what every later load shows, once the old writer's commit in
/// flight settled. A batch the store ordered before the acquire shows from
/// that first listing on, in both its scopes; one ordered after it never
/// shows. The old writer's commit is polled 0 to 8 times before the
/// takeover, so a store that takes a batch's place in its order before it
/// makes the batch visible is met between the two.
async fn an_acquire_decides_the_cut(
    chapter: &mut Chapter<'_>,
    mut writer: Writer,
) -> Result<Writer, ConformanceFailure> {
    const STEP: &str = "an_acquire_decides_the_cut";
    let steps = chapter.steps;
    for polls in [0_usize, 1, 2, 3, 5, 8] {
        // Two scopes of two kinds; no record, since the listing row reads
        // the record kind exactly.
        let u = scope_ref(&steps, STEP, ScopeKind::Session, &format!("cut-{polls}-u"))?;
        let v = scope_ref(&steps, STEP, ScopeKind::Mob, &format!("cut-{polls}-v"))?;
        let base_id = chapter.mint(STEP)?;
        chapter
            .commit(
                STEP,
                &writer,
                base_id.clone(),
                vec![
                    create(&u, "base", Vec::new()),
                    create(&v, "base", Vec::new()),
                ],
            )
            .await?;
        let k_id = chapter.mint(STEP)?;
        let k = batch(
            &steps,
            STEP,
            k_id.clone(),
            &writer,
            vec![
                update(&u, ScopeVersion::FIRST, Some("k"), Vec::new()),
                update(&v, ScopeVersion::FIRST, Some("k"), Vec::new()),
            ],
        )?;
        let base = shown(ScopeVersion::FIRST, &base_id, "base", Vec::new());
        let landed = shown(V2, &k_id, "k", Vec::new());

        let mut pending = writer.store.commit(&k);
        let early = poll_up_to(&mut pending, polls).await;
        let acknowledged_early = matches!(early, Some(Ok(())));
        let next = chapter.takeover(STEP, writer.token).await?;
        let scopes = [&u, &v];
        let first = cut_view(&steps, STEP, next.store.as_ref(), &scopes).await?;
        let answered = if let Some(answered) = early {
            drop(pending);
            answered
        } else {
            pending.await
        };
        drop(writer);
        let second = cut_view(&steps, STEP, next.store.as_ref(), &scopes).await?;
        let witness = chapter.factory.open().await?;
        let witnessed = [
            load_shown(&steps, STEP, witness.as_ref(), &u).await?,
            load_shown(&steps, STEP, witness.as_ref(), &v).await?,
        ];
        steps.ensure(
            STEP,
            first == second && witnessed[..] == first.loaded[..],
            format!(
                "{polls} polls: what the new writer lists and loads right after its acquire must not change once the old writer's commit settled: right after {first:?}, after {second:?}, a new handle {witnessed:?}"
            ),
        )?;
        steps.ensure(
            STEP,
            first
                .listed
                .iter()
                .zip(&first.loaded)
                .all(|(listed, loaded)| *listed == loaded.head),
            format!(
                "{polls} polls: right after the acquire, each listing names the head its load shows: {first:?}"
            ),
        )?;
        let shows_k = first.loaded.iter().all(|view| *view == landed);
        steps.ensure(
            STEP,
            shows_k || first.loaded.iter().all(|view| *view == base),
            format!("{polls} polls: the batch shows in both its scopes or in neither: {first:?}"),
        )?;
        steps.ensure(
            STEP,
            shows_k || !acknowledged_early,
            format!("{polls} polls: a batch acknowledged before the acquire shows right after it"),
        )?;
        steps.ensure(
            STEP,
            !(shows_k && matches!(answered, Err(HostStoreError::FencedOut { .. }))),
            format!("{polls} polls: a batch answered FencedOut never shows"),
        )?;
        writer = next;
    }
    Ok(writer)
}

type Loaded = Result<Option<VersionedHead>, HostStoreError>;

fn written_by(load: &Loaded) -> Option<&CommitId> {
    match load {
        Ok(Some(head)) => Some(&head.commit_id),
        _ => None,
    }
}

/// Two batches for one version of a scope, under one token: every load
/// resolves them the same way, and the batch that loses is invisible in all
/// its scopes.
async fn same_version_twice(
    chapter: &mut Chapter<'_>,
    writer: &Writer,
) -> Result<(), ConformanceFailure> {
    const STEP: &str = "same_version_twice";
    let steps = chapter.steps;
    let s = scope_ref(&steps, STEP, ScopeKind::Session, "twice-s")?;
    let t = scope_ref(&steps, STEP, ScopeKind::Mob, "twice-t")?;
    let u = scope_ref(&steps, STEP, ScopeKind::Mob, "twice-u")?;
    let base_id = chapter.mint(STEP)?;
    let created = vec![
        create(&s, "base", Vec::new()),
        create(&t, "base", Vec::new()),
        create(&u, "base", Vec::new()),
    ];
    chapter
        .commit(STEP, writer, base_id.clone(), created)
        .await?;
    let x_id = chapter.mint(STEP)?;
    let batch_x = batch(
        &steps,
        STEP,
        x_id.clone(),
        writer,
        vec![
            update(&s, ScopeVersion::FIRST, Some("x"), Vec::new()),
            update(&t, ScopeVersion::FIRST, Some("x"), Vec::new()),
        ],
    )?;
    let y_id = chapter.mint(STEP)?;
    let batch_y = batch(
        &steps,
        STEP,
        y_id.clone(),
        writer,
        vec![
            update(&s, ScopeVersion::FIRST, Some("y"), Vec::new()),
            update(&u, ScopeVersion::FIRST, Some("y"), Vec::new()),
        ],
    )?;
    steps.wrap(STEP, writer.store.commit(&batch_x).await)?;
    let refused = match writer.store.commit(&batch_y).await {
        Ok(()) => false,
        Err(HostStoreError::Conflict { scope, current }) if scope == s && current == Some(V2) => {
            true
        }
        Err(error) => {
            return Err(steps.fail(
                STEP,
                format!("a second batch for one version must land or answer Conflict on {s} at version 2, got {error}"),
            ));
        }
    };

    let witness = chapter.factory.open().await?;
    let mut loads = Vec::new();
    for store in [
        writer.store.as_ref(),
        writer.store.as_ref(),
        witness.as_ref(),
    ] {
        let mut load = Vec::new();
        for scope in [&s, &t, &u] {
            load.push(store.load_head(scope).await);
        }
        loads.push(load);
    }
    steps.ensure(
        STEP,
        loads.windows(2).all(|pair| pair[0] == pair[1]),
        format!("repeated loads and loads from a new handle must agree: {loads:?}"),
    )?;
    if matches!(loads[0][0], Err(HostStoreError::Conflict { .. })) {
        return Ok(());
    }
    let (s_by, t_by, u_by) = (
        written_by(&loads[0][0]),
        written_by(&loads[0][1]),
        written_by(&loads[0][2]),
    );
    if s_by == Some(&x_id) {
        steps.ensure(
            STEP,
            t_by == Some(&x_id) && u_by == Some(&base_id),
            format!("{s} shows the first batch, so {t} shows it too and {u} keeps its first version: {loads:?}"),
        )
    } else if s_by == Some(&y_id) {
        steps.ensure(
            STEP,
            !refused,
            format!("a batch refused at commit never shows, but {s} shows it"),
        )?;
        steps.ensure(
            STEP,
            u_by == Some(&y_id) && t_by == Some(&base_id),
            format!("{s} shows the second batch, so {u} shows it too and {t} keeps its first version: {loads:?}"),
        )
    } else {
        Err(steps.fail(
            STEP,
            format!("{s} must show one of the two batches or load as a typed conflict: {loads:?}"),
        ))
    }
}

/// A scope whose load answers a typed conflict (obligation 4 met at load) is
/// listed per scope: a listing of its kind names it under `conflicts`, with
/// the version its load names, ascending commit ids without repeats (or
/// none), and every other scope of the kind as usual, and never fails the
/// page for it; listing it again reports the same version and ids. A read of
/// its rows answers the same conflict: Core reads a scope's rows against the
/// head it listed, and a store that served one batch's rows would let it
/// fold a scope whose conflict arose after the open's listing. A store
/// that refuses the second batch at commit, or resolves the pair at load by
/// a fixed rule ([`same_version_twice`]), holds no such scope, and the row
/// checks nothing more. A store that resolves the pair only when it folds
/// its batches runs its fold between and after them
/// ([`HostStoreFactory::fold_now`]); one with no fold to run here proves its
/// conflict listing in its own tests.
async fn a_conflicted_scope_is_listed_typed(
    chapter: &mut Chapter<'_>,
    writer: &Writer,
) -> Result<(), ConformanceFailure> {
    const STEP: &str = "a_conflicted_scope_is_listed_typed";
    let steps = chapter.steps;
    let c = scope_ref(&steps, STEP, ScopeKind::Mob, "conflict-c")?;
    let n = scope_ref(&steps, STEP, ScopeKind::Mob, "conflict-n")?;
    let base_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            writer,
            base_id,
            vec![
                create(&c, "base", Vec::new()),
                create(&n, "base", Vec::new()),
            ],
        )
        .await?;
    let x_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            writer,
            x_id,
            vec![update(&c, ScopeVersion::FIRST, Some("x"), Vec::new())],
        )
        .await?;
    chapter.factory.fold_now().await?;
    let y_id = chapter.mint(STEP)?;
    let batch_y = batch(
        &steps,
        STEP,
        y_id,
        writer,
        vec![update(&c, ScopeVersion::FIRST, Some("y"), Vec::new())],
    )?;
    match writer.store.commit(&batch_y).await {
        Ok(()) => {}
        // Obligation 4 met at commit: no scope loads as a conflict.
        Err(HostStoreError::Conflict { scope, current }) if scope == c && current == Some(V2) => {
            return Ok(());
        }
        Err(error) => {
            return Err(steps.fail(
                STEP,
                format!("a second batch for one version must land or answer Conflict on {c} at version 2, got {error}"),
            ));
        }
    }
    chapter.factory.fold_now().await?;
    let version = match writer.store.load_head(&c).await {
        Err(HostStoreError::Conflict {
            scope,
            current: Some(version),
        }) if scope == c => version,
        Err(HostStoreError::Conflict { scope, current }) => {
            return Err(steps.fail(
                STEP,
                format!("a load of {c} that answers a conflict names the scope and the version that holds the two batches, got {scope} at {current:?}"),
            ));
        }
        // Resolved at load by a fixed rule: same_version_twice checked it.
        _ => return Ok(()),
    };
    match writer.store.read_rows(&c, RowIndex::new(0), ALL_ROWS).await {
        Err(HostStoreError::Conflict {
            scope,
            current: Some(current),
        }) if scope == c && current == version => {}
        other => {
            return Err(steps.fail(
                STEP,
                format!("a row read of {c} answers its conflict at version {version}, as its load does, got {other:?}"),
            ));
        }
    }
    let mut first: Option<ScopeConflict> = None;
    for _ in 0..2 {
        let listed = list_all(
            &steps,
            STEP,
            writer.store.as_ref(),
            ScopeKind::Mob,
            ALL_ROWS,
        )
        .await?;
        let conflict = listed
            .conflicts
            .iter()
            .find(|conflict| conflict.name == c.name)
            .cloned();
        steps.ensure(
            STEP,
            conflict
                .as_ref()
                .is_some_and(|conflict| conflict.version == version),
            format!("a listing of its kind names {c} under conflicts at version {version}, the version its load names, listed {conflict:?}"),
        )?;
        steps.ensure(
            STEP,
            listed.heads.iter().any(|entry| entry.name == n.name),
            format!("a listing that names a conflicted scope lists the other scopes of its kind as usual: {n} is missing"),
        )?;
        if let Some(conflict) = &conflict {
            steps.ensure(
                STEP,
                conflict.commit_ids.windows(2).all(|pair| pair[0] < pair[1]),
                format!(
                    "a conflict's commit ids are ascending, without repeats: {:?}",
                    conflict.commit_ids
                ),
            )?;
        }
        if let Some(first) = &first {
            steps.ensure(
                STEP,
                conflict.as_ref() == Some(first),
                format!("listing an unchanged conflict again reports the same version and ids: first {first:?}, then {conflict:?}"),
            )?;
        }
        first = conflict;
    }
    Ok(())
}

fn ensure_retry_answer(
    steps: &Steps,
    step: &'static str,
    answered: &Result<(), HostStoreError>,
) -> Result<(), ConformanceFailure> {
    steps.ensure(
        step,
        matches!(
            answered,
            Ok(()) | Err(HostStoreError::Conflict { .. } | HostStoreError::Invalid(_))
        ),
        format!("a retried commit id answers Ok or a typed refusal, got {answered:?}"),
    )
}

/// A commit id sent again acts once, from the same handle or a new one, and
/// before or after the scope moved on.
async fn retry(chapter: &mut Chapter<'_>, writer: &Writer) -> Result<(), ConformanceFailure> {
    const STEP: &str = "retry";
    let steps = chapter.steps;
    let r = scope_ref(&steps, STEP, ScopeKind::Session, "retry-r")?;
    let created_id = chapter.mint(STEP)?;
    chapter
        .commit(STEP, writer, created_id, vec![create(&r, "r1", Vec::new())])
        .await?;
    let r_id = chapter.mint(STEP)?;
    let batch_r = batch(
        &steps,
        STEP,
        r_id.clone(),
        writer,
        vec![update(
            &r,
            ScopeVersion::FIRST,
            Some("r2"),
            rows(&steps, STEP, &["x", "y"])?,
        )],
    )?;
    steps.wrap(STEP, writer.store.commit(&batch_r).await)?;
    let once = shown(V2, &r_id, "r2", rows(&steps, STEP, &["x", "y"])?);
    ensure_retry_answer(&steps, STEP, &writer.store.commit(&batch_r).await)?;
    ensure_shows(
        &steps,
        STEP,
        writer.store.as_ref(),
        &r,
        &once,
        "a retry from the same handle acts once",
    )
    .await?;
    let witness = chapter.factory.open().await?;
    ensure_retry_answer(&steps, STEP, &witness.commit(&batch_r).await)?;
    ensure_shows(
        &steps,
        STEP,
        witness.as_ref(),
        &r,
        &once,
        "a retry from a new handle acts once",
    )
    .await?;

    let r2_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            writer,
            r2_id.clone(),
            vec![update(&r, V2, None, rows(&steps, STEP, &["z"])?)],
        )
        .await?;
    ensure_retry_answer(&steps, STEP, &writer.store.commit(&batch_r).await)?;
    let moved_on = shown(V3, &r2_id, "r2", rows(&steps, STEP, &["x", "y", "z"])?);
    for store in [writer.store.as_ref(), witness.as_ref()] {
        ensure_shows(
            &steps,
            STEP,
            store,
            &r,
            &moved_on,
            "a retry after the scope moved on changes nothing",
        )
        .await?;
    }
    Ok(())
}

/// One kind's listing: its visible scopes' heads and its conflicted scopes,
/// each in name order.
#[derive(Debug, Default)]
struct KindListing {
    heads: Vec<ScopeHead>,
    conflicts: Vec<ScopeConflict>,
}

/// Every scope of `kind`, page after page of at most `limit` entries across
/// a page's heads and conflicts: a page with no entry ends the listing, and
/// names strictly increase across both lists, so each scope is named once,
/// in one list.
async fn list_all(
    steps: &Steps,
    step: &'static str,
    store: &dyn HostStore,
    kind: ScopeKind,
    limit: usize,
) -> Result<KindListing, ConformanceFailure> {
    let mut listed = KindListing::default();
    let mut last: Option<ScopeName> = None;
    let mut after: Option<ScopeName> = None;
    for _ in 0..MAX_PAGES {
        let page = steps.wrap(step, store.list_heads(kind, after.as_ref(), limit).await)?;
        let entries = page.heads.len() + page.conflicts.len();
        steps.ensure(
            step,
            entries <= limit,
            format!(
                "a {kind} page holds at most {limit} entries across its heads and conflicts, held {entries}"
            ),
        )?;
        if entries == 0 {
            steps.ensure(
                step,
                page.next.is_none(),
                format!(
                    "a {kind} page with no entries ends the listing, next was {:?}",
                    page.next
                ),
            )?;
            return Ok(listed);
        }
        let heads: Vec<&ScopeName> = page.heads.iter().map(|entry| &entry.name).collect();
        let conflicts: Vec<&ScopeName> = page
            .conflicts
            .iter()
            .map(|conflict| &conflict.name)
            .collect();
        for names in [&heads, &conflicts] {
            steps.ensure(
                step,
                names.windows(2).all(|pair| pair[0] < pair[1]),
                format!(
                    "a {kind} page lists its heads and its conflicts each in name order: {names:?}"
                ),
            )?;
        }
        let mut names: Vec<&ScopeName> = heads.into_iter().chain(conflicts).collect();
        names.sort();
        for name in names {
            if let Some(last) = &last {
                steps.ensure(
                    step,
                    name > last,
                    format!(
                        "a {kind} listing names every scope once, in one list, in name order: {name} came after {last}"
                    ),
                )?;
            }
            last = Some(name.clone());
        }
        listed.heads.extend(page.heads);
        listed.conflicts.extend(page.conflicts);
        match page.next {
            None => return Ok(listed),
            Some(next) => after = Some(next),
        }
    }
    Err(steps.fail(
        step,
        format!("the {kind} listing did not end within {MAX_PAGES} pages of {limit}"),
    ))
}

/// Rows keep stable indices through truncation and drops, removal takes
/// effect with its batch, listings page every visible scope exactly once in
/// name order, and a batch at the size limits lands byte-exact.
async fn rows_removal_listing(
    chapter: &mut Chapter<'_>,
    writer: &Writer,
) -> Result<(), ConformanceFailure> {
    rows_and_removal(chapter, writer).await?;
    listing(chapter, writer).await?;
    limits(chapter, writer).await
}

const ROWS_STEP: &str = "rows_removal_listing";

async fn read_from(
    steps: &Steps,
    store: &dyn HostStore,
    scope: &ScopeRef,
    from: u64,
    limit: usize,
) -> Result<Vec<Row>, ConformanceFailure> {
    steps.wrap(
        ROWS_STEP,
        store.read_rows(scope, RowIndex::new(from), limit).await,
    )
}

async fn rows_and_removal(
    chapter: &mut Chapter<'_>,
    writer: &Writer,
) -> Result<(), ConformanceFailure> {
    const STEP: &str = ROWS_STEP;
    let steps = chapter.steps;
    let store = writer.store.as_ref();
    let q = scope_ref(&steps, STEP, ScopeKind::Session, "rows-q")?;
    let all = ["q0", "q1", "q2", "q3", "q4", "q5", "q6", "q7", "q8", "q9"];
    let created_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            writer,
            created_id,
            vec![create(&q, "q", rows(&steps, STEP, &all)?)],
        )
        .await?;
    for from in [0_u64, 3, 8, 10, 50] {
        for limit in [4_usize, 10, 100] {
            let read = read_from(&steps, store, &q, from, limit).await?;
            let start = (from as usize).min(all.len());
            let end = start.saturating_add(limit).min(all.len());
            steps.ensure(
                STEP,
                rows_are(&read, &all[start..end]),
                format!(
                    "rows from {from} with limit {limit} must be {:?}, read {} rows",
                    &all[start..end],
                    read.len()
                ),
            )?;
        }
    }

    let truncated_id = chapter.mint(STEP)?;
    let truncate = ScopeUpdate {
        append: rows(&steps, STEP, &["n7"])?,
        truncate_after: Some(RowIndex::new(7)),
        ..change(&q, ScopeVersion::FIRST)
    };
    chapter
        .commit(STEP, writer, truncated_id, vec![truncate])
        .await?;
    let read = read_from(&steps, store, &q, 0, 100).await?;
    let truncated = ["q0", "q1", "q2", "q3", "q4", "q5", "q6", "n7"];
    steps.ensure(
        STEP,
        rows_are(&read, &truncated),
        format!(
            "a truncate after 7 with an append leaves {truncated:?}, read {} rows",
            read.len()
        ),
    )?;

    let dropped_id = chapter.mint(STEP)?;
    let drop_three = ScopeUpdate {
        drop_before: Some(RowIndex::new(3)),
        ..change(&q, V2)
    };
    chapter
        .commit(STEP, writer, dropped_id, vec![drop_three])
        .await?;
    let read = read_from(&steps, store, &q, 3, 100).await?;
    steps.ensure(
        STEP,
        rows_are(&read, &truncated[3..]),
        format!(
            "after a drop before 3 the rows from 3 are {:?}, read {} rows",
            &truncated[3..],
            read.len()
        ),
    )?;
    let below = store.read_rows(&q, RowIndex::new(0), 100).await;
    steps.ensure(
        STEP,
        matches!(below, Err(HostStoreError::Invalid(_))),
        format!(
            "reading from below the first visible row must answer Invalid, got {} rows or {:?}",
            below.as_ref().map_or(0, Vec::len),
            below.as_ref().err()
        ),
    )?;

    let past_end_id = chapter.mint(STEP)?;
    let drop_all = ScopeUpdate {
        drop_before: Some(RowIndex::new(100)),
        ..change(&q, V3)
    };
    chapter
        .commit(STEP, writer, past_end_id, vec![drop_all])
        .await?;
    let read = read_from(&steps, store, &q, 8, 100).await?;
    steps.ensure(
        STEP,
        read.is_empty(),
        format!(
            "a drop past the end removes every row, read {} rows",
            read.len()
        ),
    )?;
    let appended_id = chapter.mint(STEP)?;
    let append = ScopeUpdate {
        append: rows(&steps, STEP, &["p8"])?,
        ..change(&q, ScopeVersion::new(4))
    };
    chapter
        .commit(STEP, writer, appended_id, vec![append])
        .await?;
    let read = read_from(&steps, store, &q, 8, 100).await?;
    steps.ensure(
        STEP,
        rows_are(&read, &["p8"]),
        format!(
            "a drop past the end keeps the end, so the next row takes index 8; read {} rows from 8",
            read.len()
        ),
    )?;

    let head_only_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            writer,
            head_only_id.clone(),
            vec![update(&q, ScopeVersion::new(5), Some("moved"), Vec::new())],
        )
        .await?;
    let head = steps.wrap(STEP, store.load_head(&q).await)?;
    let read = read_from(&steps, store, &q, 8, 100).await?;
    steps.ensure(
        STEP,
        head == Some(VersionedHead {
            version: ScopeVersion::new(6),
            commit_id: head_only_id,
            head: b"moved".to_vec(),
        }) && rows_are(&read, &["p8"]),
        format!(
            "a head-only update moves the head and keeps the rows: {head:?}, {} rows from 8",
            read.len()
        ),
    )?;

    let deleted_id = chapter.mint(STEP)?;
    let delete = ScopeUpdate {
        delete: true,
        ..change(&q, ScopeVersion::new(6))
    };
    chapter
        .commit(STEP, writer, deleted_id, vec![delete])
        .await?;
    let gone = Shown {
        head: None,
        rows: Vec::new(),
    };
    ensure_shows(
        &steps,
        STEP,
        store,
        &q,
        &gone,
        "a deleted scope loads nothing and has no rows",
    )
    .await?;
    let sessions = list_all(&steps, STEP, store, ScopeKind::Session, ALL_ROWS).await?;
    steps.ensure(
        STEP,
        sessions.heads.iter().all(|entry| entry.name != q.name)
            && sessions
                .conflicts
                .iter()
                .all(|conflict| conflict.name != q.name),
        format!("a deleted scope is not listed: {q}"),
    )
}

async fn listing(chapter: &mut Chapter<'_>, writer: &Writer) -> Result<(), ConformanceFailure> {
    const STEP: &str = ROWS_STEP;
    const RECORDS: usize = 210;
    const PER_BATCH: usize = 30;
    let steps = chapter.steps;
    let store = writer.store.as_ref();
    let names: Vec<String> = (0..RECORDS)
        .map(|index| format!("list-{index:03}"))
        .collect();
    let mut expected: BTreeMap<String, VersionedHead> = BTreeMap::new();
    for start in (0..RECORDS).step_by(PER_BATCH) {
        let id = chapter.mint(STEP)?;
        let mut created = Vec::with_capacity(PER_BATCH);
        for name in &names[start..(start + PER_BATCH).min(RECORDS)] {
            created.push(create(
                &scope_ref(&steps, STEP, ScopeKind::Record, name)?,
                "v1",
                Vec::new(),
            ));
            expected.insert(
                name.clone(),
                VersionedHead {
                    version: ScopeVersion::FIRST,
                    commit_id: id.clone(),
                    head: b"v1".to_vec(),
                },
            );
        }
        chapter.commit(STEP, writer, id, created).await?;
    }
    let identities = ["identity-0", "identity-1", "identity-2"];
    let identities_id = chapter.mint(STEP)?;
    let mut created = Vec::with_capacity(identities.len());
    for name in identities {
        created.push(create(
            &scope_ref(&steps, STEP, ScopeKind::Identity, name)?,
            "identity",
            Vec::new(),
        ));
    }
    chapter.commit(STEP, writer, identities_id, created).await?;
    let moved_id = chapter.mint(STEP)?;
    let mut moved = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let scope = scope_ref(&steps, STEP, ScopeKind::Record, name)?;
        if index % 21 == 0 {
            moved.push(ScopeUpdate {
                delete: true,
                ..change(&scope, ScopeVersion::FIRST)
            });
            expected.remove(name);
        } else if index % 7 == 3 {
            moved.push(update(&scope, ScopeVersion::FIRST, Some("v2"), Vec::new()));
            expected.insert(
                name.clone(),
                VersionedHead {
                    version: V2,
                    commit_id: moved_id.clone(),
                    head: b"v2".to_vec(),
                },
            );
        }
    }
    chapter.commit(STEP, writer, moved_id, moved).await?;

    let visible: Vec<&str> = expected.keys().map(String::as_str).collect();
    for limit in [16, 1_000] {
        let listed = list_all(&steps, STEP, store, ScopeKind::Record, limit)
            .await?
            .heads;
        let names_listed: Vec<&str> = listed.iter().map(|entry| entry.name.as_str()).collect();
        steps.ensure(
            STEP,
            names_listed == visible,
            format!("pages of {limit} must list every visible record once, in name order: {names_listed:?}"),
        )?;
        for entry in &listed {
            let loaded = steps.wrap(
                STEP,
                store
                    .load_head(&ScopeRef::new(ScopeKind::Record, entry.name.clone()))
                    .await,
            )?;
            steps.ensure(
                STEP,
                loaded.as_ref() == Some(&entry.head)
                    && expected.get(entry.name.as_str()) == Some(&entry.head),
                format!("the listed head of {} must be its visible head: listed {:?}, loaded {loaded:?}", entry.name, entry.head),
            )?;
        }
    }
    let after = steps.wrap(STEP, ScopeName::try_new("list-100"))?;
    let page = steps.wrap(
        STEP,
        store.list_heads(ScopeKind::Record, Some(&after), 5).await,
    )?;
    let paged: Vec<&str> = page.heads.iter().map(|entry| entry.name.as_str()).collect();
    let following: Vec<&str> = visible
        .iter()
        .copied()
        .filter(|name| *name > "list-100")
        .take(5)
        .collect();
    steps.ensure(
        STEP,
        paged == following,
        format!("the 5 records after list-100 must be {following:?}, listed {paged:?}"),
    )?;
    let listed = list_all(&steps, STEP, store, ScopeKind::Identity, ALL_ROWS)
        .await?
        .heads;
    let names_listed: Vec<&str> = listed.iter().map(|entry| entry.name.as_str()).collect();
    steps.ensure(
        STEP,
        names_listed == identities,
        format!("the identity listing must be exactly {identities:?}, listed {names_listed:?}"),
    )
}

async fn limits(chapter: &mut Chapter<'_>, writer: &Writer) -> Result<(), ConformanceFailure> {
    const STEP: &str = ROWS_STEP;
    const LIMIT_ROWS: usize = MAX_BATCH_BYTES / MAX_ROW_BYTES;
    let steps = chapter.steps;
    let fill = |index: usize| (index as u8).wrapping_add(1);
    let scope = scope_ref(&steps, STEP, ScopeKind::Session, "limits")?;
    let created_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            writer,
            created_id,
            vec![create(&scope, "limits", Vec::new())],
        )
        .await?;
    let append = (0..LIMIT_ROWS)
        .map(|index| steps.wrap(STEP, Row::try_new(vec![fill(index); MAX_ROW_BYTES])))
        .collect::<Result<Vec<_>, _>>()?;
    let full_id = chapter.mint(STEP)?;
    let full = batch(
        &steps,
        STEP,
        full_id,
        writer,
        vec![update(&scope, ScopeVersion::FIRST, None, append)],
    )?;
    steps.ensure(
        STEP,
        full.payload_bytes() == MAX_BATCH_BYTES,
        format!(
            "the limits batch must carry exactly {MAX_BATCH_BYTES} bytes, carries {}",
            full.payload_bytes()
        ),
    )?;
    steps.wrap(STEP, writer.store.commit(&full).await)?;
    drop(full);
    let read = steps.wrap(
        STEP,
        writer
            .store
            .read_rows(&scope, RowIndex::new(0), LIMIT_ROWS)
            .await,
    )?;
    steps.ensure(
        STEP,
        read.len() == LIMIT_ROWS
            && read.iter().enumerate().all(|(index, row)| {
                row.len() == MAX_ROW_BYTES && row.as_bytes().iter().all(|byte| *byte == fill(index))
            }),
        format!(
            "{LIMIT_ROWS} rows of {MAX_ROW_BYTES} bytes must read back byte-exact, read {} rows",
            read.len()
        ),
    )
}

/// What a listing shows of one scope: its visible head, or the conflict its
/// load answers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Listed {
    Head(VersionedHead),
    Conflict {
        version: ScopeVersion,
        commit_ids: Vec<CommitId>,
    },
}

impl Listed {
    fn head(&self) -> Option<&VersionedHead> {
        match self {
            Self::Head(head) => Some(head),
            Self::Conflict { .. } => None,
        }
    }
}

/// A listing of the four scope kinds, by kind and name: a scope that moves
/// between the heads and the conflicts is a difference.
type Listing = BTreeMap<(ScopeKind, ScopeName), Listed>;

/// The kinds the relisting row lists, as Core lists them.
const KINDS: [ScopeKind; 4] = [
    ScopeKind::Session,
    ScopeKind::Identity,
    ScopeKind::Mob,
    ScopeKind::Record,
];

/// The page limit the relisting row asks for: four sessions a page, so that
/// kind takes several pages, and 16 of every other kind.
fn relist_limit(kind: ScopeKind) -> usize {
    if kind == ScopeKind::Session { 4 } else { 16 }
}

fn add_listed(listing: &mut Listing, kind: ScopeKind, listed: KindListing) {
    for entry in listed.heads {
        listing.insert((kind, entry.name), Listed::Head(entry.head));
    }
    for conflict in listed.conflicts {
        listing.insert(
            (kind, conflict.name),
            Listed::Conflict {
                version: conflict.version,
                commit_ids: conflict.commit_ids,
            },
        );
    }
}

/// Every scope of the four kinds, one kind after another.
async fn list_kinds_in_turn(
    steps: &Steps,
    step: &'static str,
    store: &dyn HostStore,
) -> Result<Listing, ConformanceFailure> {
    let mut listing = Listing::new();
    for kind in KINDS {
        let listed = list_all(steps, step, store, kind, relist_limit(kind)).await?;
        add_listed(&mut listing, kind, listed);
    }
    Ok(listing)
}

/// Every scope of the four kinds, the kinds at once on tasks of their own
/// (as Core lists them), each kind's pages in order.
#[cfg(not(target_arch = "wasm32"))]
async fn list_kinds_at_once(
    steps: &Steps,
    step: &'static str,
    store: &Arc<dyn HostStore>,
) -> Result<Listing, ConformanceFailure> {
    let tasks: Vec<_> = KINDS
        .into_iter()
        .map(|kind| {
            let store = Arc::clone(store);
            let steps = *steps;
            tokio::spawn(async move {
                let listed =
                    list_all(&steps, step, store.as_ref(), kind, relist_limit(kind)).await?;
                Ok::<_, ConformanceFailure>((kind, listed))
            })
        })
        .collect();
    let mut listing = Listing::new();
    for task in tasks {
        match task.await {
            Ok(listed) => {
                let (kind, listed) = listed?;
                add_listed(&mut listing, kind, listed);
            }
            Err(error) => {
                return Err(steps.fail(step, format!("a listing task ended abnormally: {error}")));
            }
        }
    }
    Ok(listing)
}

/// Every scope of the four kinds; one kind after another where the chapter
/// spawns no tasks.
#[cfg(target_arch = "wasm32")]
async fn list_kinds_at_once(
    steps: &Steps,
    step: &'static str,
    store: &Arc<dyn HostStore>,
) -> Result<Listing, ConformanceFailure> {
    list_kinds_in_turn(steps, step, store.as_ref()).await
}

/// Where two listings differ, for a failure's message.
fn listing_diff(expected: &Listing, listed: &Listing) -> String {
    let mut diff = Vec::new();
    for (key, head) in expected {
        match listed.get(key) {
            Some(seen) if seen == head => {}
            seen => diff.push(format!(
                "{} {}: expected {head:?}, listed {seen:?}",
                key.0, key.1
            )),
        }
    }
    for (key, seen) in listed {
        if !expected.contains_key(key) {
            diff.push(format!(
                "{} {}: not expected, listed {seen:?}",
                key.0, key.1
            ));
        }
    }
    diff.join("; ")
}

/// A process that stopped acquires the fence again on its own handle, as
/// Core's writer does after a failed renew, and lists the four kinds at
/// once, as Core does: the listing shows every batch another process
/// committed meanwhile (creates, updates and deletes, over several kinds and
/// a kind of several pages), whatever this handle listed or wrote before. A
/// first acquire's listing shows the previous holder's batches the same way
/// (the open's case), and once the writer commits again, its next listing
/// shows that commit.
async fn reacquire_lists_another_writers_commits(
    chapter: &mut Chapter<'_>,
    writer: Writer,
) -> Result<Writer, ConformanceFailure> {
    const STEP: &str = "reacquire_lists_another_writers_commits";
    let steps = chapter.steps;
    let s1 = scope_ref(&steps, STEP, ScopeKind::Session, "relist-s1")?;
    let s2 = scope_ref(&steps, STEP, ScopeKind::Session, "relist-s2")?;
    let s3 = scope_ref(&steps, STEP, ScopeKind::Session, "relist-s3")?;
    let s4 = scope_ref(&steps, STEP, ScopeKind::Session, "relist-s4")?;
    let record = scope_ref(&steps, STEP, ScopeKind::Record, "relist-r")?;
    let doomed = scope_ref(&steps, STEP, ScopeKind::Record, "relist-d")?;
    let mob = scope_ref(&steps, STEP, ScopeKind::Mob, "relist-m")?;

    // The writer commits, then lists every kind.
    let c1 = chapter.mint(STEP)?;
    let created = [&s1, &s2, &s3, &record, &doomed]
        .into_iter()
        .map(|scope| create(scope, "a1", Vec::new()))
        .collect();
    chapter.commit(STEP, &writer, c1, created).await?;
    let before = list_kinds_in_turn(&steps, STEP, writer.store.as_ref()).await?;

    // Another process acquires once the writer's lease ran out, lists what
    // the writer committed, and commits over three kinds.
    steps.wrap(STEP, writer.store.renew_fence(writer.token).await)?;
    let other_store = chapter.factory.open().await?;
    let held = other_store.acquire_fence(AcquireMode::Exclusive).await;
    steps.ensure(
        STEP,
        matches!(held, Err(HostStoreError::Held { holder, remaining }) if holder == writer.token && !remaining.is_zero()),
        format!(
            "an exclusive acquire beside the live holder {} must answer Held by it with lease left, got {held:?}",
            writer.token
        ),
    )?;
    chapter.factory.lapse_fence_leases().await?;
    let grant = steps.wrap(
        STEP,
        other_store.acquire_fence(AcquireMode::Exclusive).await,
    )?;
    steps.ensure(
        STEP,
        grant.token > writer.token && grant.superseded_lease.is_zero(),
        format!(
            "an exclusive acquire after every lease lapsed must answer a token above {} and supersede no lease, got {grant:?}",
            writer.token
        ),
    )?;
    let other = Writer {
        store: other_store,
        token: grant.token,
    };
    let first = list_kinds_in_turn(&steps, STEP, other.store.as_ref()).await?;
    steps.ensure(
        STEP,
        first == before,
        format!(
            "a first acquire's listing shows every batch of the holder before it: {}",
            listing_diff(&before, &first)
        ),
    )?;
    let c2 = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            &other,
            c2.clone(),
            vec![
                update(&s2, ScopeVersion::FIRST, Some("b2"), Vec::new()),
                update(&record, ScopeVersion::FIRST, Some("b2"), Vec::new()),
                ScopeUpdate {
                    delete: true,
                    ..change(&doomed, ScopeVersion::FIRST)
                },
                create(&s4, "b1", Vec::new()),
                create(&mob, "b1", Vec::new()),
            ],
        )
        .await?;
    let other_token = other.token;
    drop(other);
    chapter.factory.lapse_fence_leases().await?;

    // The writer acquires again on its own handle and lists every kind.
    let grant = steps.wrap(
        STEP,
        writer.store.acquire_fence(AcquireMode::Exclusive).await,
    )?;
    steps.ensure(
        STEP,
        grant.token > other_token && grant.superseded_lease.is_zero(),
        format!(
            "the stopped writer's second acquire on its own handle must answer a token above {other_token} and supersede no lease, got {grant:?}"
        ),
    )?;
    let writer = Writer {
        store: writer.store,
        token: grant.token,
    };
    let relisted = list_kinds_at_once(&steps, STEP, &writer.store).await?;
    let by_other = |version: ScopeVersion, head: &str| {
        Listed::Head(VersionedHead {
            version,
            commit_id: c2.clone(),
            head: head.as_bytes().to_vec(),
        })
    };
    let mut expected = before.clone();
    expected.insert((ScopeKind::Session, s2.name.clone()), by_other(V2, "b2"));
    expected.insert((ScopeKind::Record, record.name.clone()), by_other(V2, "b2"));
    expected.remove(&(ScopeKind::Record, doomed.name.clone()));
    expected.insert(
        (ScopeKind::Session, s4.name.clone()),
        by_other(ScopeVersion::FIRST, "b1"),
    );
    expected.insert(
        (ScopeKind::Mob, mob.name.clone()),
        by_other(ScopeVersion::FIRST, "b1"),
    );
    steps.ensure(
        STEP,
        relisted == expected,
        format!(
            "after a second acquire on the same handle, the listing shows what it showed before with the other writer's batch applied: {}",
            listing_diff(&expected, &relisted)
        ),
    )?;
    for scope in [&s1, &s2, &s3, &s4, &record, &doomed, &mob] {
        let loaded = steps.wrap(STEP, writer.store.load_head(scope).await)?;
        let listed = relisted
            .get(&(scope.kind, scope.name.clone()))
            .and_then(Listed::head);
        steps.ensure(
            STEP,
            loaded.as_ref() == listed,
            format!(
                "{scope} loads as the listing after the second acquire names it: loaded {loaded:?}, listed {listed:?}"
            ),
        )?;
    }

    // The writer renews and commits under its new token; its next listing
    // shows that commit.
    steps.wrap(STEP, writer.store.renew_fence(writer.token).await)?;
    let c3 = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            &writer,
            c3.clone(),
            vec![update(&s2, V2, Some("a3"), Vec::new())],
        )
        .await?;
    let mut sessions = Listing::new();
    let listed = list_all(
        &steps,
        STEP,
        writer.store.as_ref(),
        ScopeKind::Session,
        relist_limit(ScopeKind::Session),
    )
    .await?;
    add_listed(&mut sessions, ScopeKind::Session, listed);
    let mut expected: Listing = relisted
        .into_iter()
        .filter(|((kind, _), _)| *kind == ScopeKind::Session)
        .collect();
    expected.insert(
        (ScopeKind::Session, s2.name.clone()),
        Listed::Head(VersionedHead {
            version: V3,
            commit_id: c3,
            head: b"a3".to_vec(),
        }),
    );
    steps.ensure(
        STEP,
        sessions == expected,
        format!(
            "the listing after the writer committed again shows that commit: {}",
            listing_diff(&expected, &sessions)
        ),
    )?;
    Ok(writer)
}

/// A holder's acquire on its own handle is dropped part way, as Core drops
/// an acquire of its re-acquire at its timeout, and the holder acquires
/// again on that handle. A store may keep the progress of an unfinished
/// acquire in its handle, but the handle's next acquires answer from what
/// the store shows in their own call, as a new handle's would.
///
/// The row runs once for each drop point: first at the acquire's first
/// wait, then at every further point the factory names
/// ([`HostStoreFactory::further_acquire_drops`]). Core's timeout can drop an
/// acquire at any of its waits, and a pass sees what a handle keeps only as
/// far as the acquire got by its drop point: a pass is necessary, not proof.
/// The row tells the factory each answer it took
/// ([`HostStoreFactory::row_note`]).
async fn an_acquire_dropped_part_way(
    chapter: &mut Chapter<'_>,
    writer: Writer,
) -> Result<Writer, ConformanceFailure> {
    let mut points = vec![AcquireDrop::FirstWait];
    points.extend(chapter.factory.further_acquire_drops());
    // Acquires the row dropped in flight, over all its passes.
    let mut dropped = 0;
    let mut writer = writer;
    for (index, point) in points.into_iter().enumerate() {
        writer = an_acquire_dropped_at(chapter, writer, index + 1, point, &mut dropped).await?;
    }
    Ok(writer)
}

/// How often one pass of [`an_acquire_dropped_part_way`] takes an acquire
/// that meets a late grant before its drop point (it is held by that grant,
/// or the store voids that grant and grants above it), and starts again. A
/// store that completes dropped acquires late needs one start for each such
/// grant. A store that grants a token to nobody after every lapse would
/// never let the pass reach its drop point. The bound is the row's own, not
/// a rule of the contract.
const LATE_GRANTS_PER_PASS: usize = 4;

/// One pass of [`an_acquire_dropped_part_way`]: the holder's acquire is
/// dropped at `point`.
///
/// Every lease lapses first, so the acquire is exclusive with no holder in
/// its way. One that answers before its drop point is an ordinary grant, and
/// the pass checks nothing more. Otherwise the call is dropped, and the
/// store says what it left by how it answers the holder's own token, first
/// a commit and then a renew:
///
/// - served (the commit lands, the renew succeeds): no higher token is
///   granted, and after the renew the holder's lease is live again;
/// - `Unavailable`: the store does not serve the token now. Nothing of the
///   batch was applied, and the renew gave its caller no lease;
/// - `FencedOut`: a higher token was granted, and the answer names one.
///   The holder's token is never accepted again: a renew after a commit
///   that answered `FencedOut` does not succeed, and the same commit sent
///   again does not land. Of the token an answer names the row asks only
///   that it is above the holder's. No call was returned that token, so
///   the row never presents it for a renew and rests no step on it: its
///   grant may be gone at the next call, and a later answer may name
///   another token.
///
/// After a renew that succeeded the holder's lease is live. After a refusal
/// a new process makes a lease live: its exclusive acquire is granted, or it
/// is held by a token above the holder's, the dropped call's grant, and
/// then takes the fence over, so that the pass goes on with a token a call
/// returned. Where the store wrote the renew before it refused it, other
/// processes count that lease, for no longer than one declared lease: the
/// new process is then first held by the holder's own token, and acquires
/// again once every lease lapsed again. From then on the lease of a
/// returned token is live to the end of the pass. The handle's next
/// exclusive acquire answers `Held`, naming that holder or a later one (a
/// store with visibility lag may still grant the dropped call on a read
/// that missed the lease), never a grant: not the grant the dropped call
/// was given, and not one decided on what the dropped call read. The
/// takeover after it answers a token above every token the store named or
/// returned, with what remains of the live holder's lease, and the holder's
/// first token then renews `FencedOut` naming it. A token the store named
/// that no call was returned admits no commit after that takeover. A commit
/// acknowledged while no higher token was granted stays visible through all
/// of it, and one that was refused shows nowhere.
///
/// The dropped acquire is exclusive, not a takeover: a store may complete a
/// request its caller dropped, and a takeover completed after this row's own
/// would supersede it. A store may complete a dropped exclusive acquire too,
/// once no lease is live: the leases a pass lets lapse may let through an
/// acquire that an earlier pass dropped. The pass's own acquire then answers
/// `Held` by that grant before its drop point; the holder takes the fence
/// over, every lease lapses again, and the pass starts again at the same
/// point. A store may answer that state itself: its acquire voids the grant
/// the earlier call on this handle was not returned and grants above it,
/// carrying what remained of the voided grant's lease, which is never
/// longer than the lease the store declared. That grant is the
/// holder's own: the token it held renews `FencedOut` naming it, every lease
/// lapses again, and the pass starts again at the same point. The row
/// cannot tell this from a grant that carries a lease no grant left, and
/// takes both as long as the lease carried is no longer than the lease the
/// store declared. It takes either answer for a late grant only once it has
/// dropped an acquire, and at most [`LATE_GRANTS_PER_PASS`] times in one
/// pass, both counted together. Before it has dropped one, no call of the
/// row is unanswered: the token was granted to nobody and the lease belongs
/// to no grant, and the answer fails, as it does wherever the chapter
/// acquires once every lease lapsed. The row does not count the tokens a
/// store names beyond that.
async fn an_acquire_dropped_at(
    chapter: &mut Chapter<'_>,
    writer: Writer,
    pass: usize,
    point: AcquireDrop,
    dropped: &mut usize,
) -> Result<Writer, ConformanceFailure> {
    const STEP: &str = "an_acquire_dropped_part_way";
    let steps = chapter.steps;
    let factory = chapter.factory;
    let note = |line: String| factory.row_note(STEP, &format!("pass {pass}: {line}"));
    let Writer {
        store,
        token: mut held,
    } = writer;
    // The highest token the store named in this pass that no call was
    // returned.
    let mut named: Option<FenceToken> = None;
    // How often this pass started again after a late grant.
    let mut late_grants = 0;
    // The pass's acquire, dropped at its point. Where a grant of an earlier
    // dropped acquire holds the fence first, the holder takes the fence
    // over and the pass starts again, at the same point.
    loop {
        chapter.factory.lapse_fence_leases().await?;
        let mut pending = store.acquire_fence(AcquireMode::Exclusive);
        let early = poll_until(&mut pending, point).await;
        // A call still in flight is dropped here, part way.
        drop(pending);
        match early {
            None => break,
            // The acquire answered before its drop point: an ordinary grant.
            Some(Ok(grant)) if grant.token > held && grant.superseded_lease.is_zero() => {
                note(format!(
                    "the acquire answered before its drop {point}, with token {}",
                    grant.token
                ));
                return Ok(Writer {
                    store,
                    token: grant.token,
                });
            }
            // The leases this pass let lapse let through an acquire that an
            // earlier pass dropped: its grant holds the fence, and nobody
            // holds its answer. The holder takes the fence over. Before the
            // row has dropped any acquire no call of it is unanswered, and
            // the answer fails in the arm below.
            Some(Err(HostStoreError::Held { holder, remaining }))
                if *dropped > 0 && holder > held && !remaining.is_zero() =>
            {
                steps.ensure(
                    STEP,
                    late_grants < LATE_GRANTS_PER_PASS,
                    format!(
                        "an exclusive acquire after every lease lapsed was held by token {holder}, which no call was returned, after the holder took the fence over from {late_grants} late grants in one pass: the row takes no more. This bound is the row's own"
                    ),
                )?;
                late_grants += 1;
                named = named.max(Some(holder));
                let grant = steps.wrap(STEP, store.acquire_fence(AcquireMode::Takeover).await)?;
                steps.ensure(
                    STEP,
                    grant.token > holder,
                    format!(
                        "a takeover must answer a token above every token the store named or returned before it, the highest being {holder}, got {}",
                        grant.token
                    ),
                )?;
                let renewed_after = store.renew_fence(held).await;
                steps.ensure(
                    STEP,
                    renewed_after
                        == Err(HostStoreError::FencedOut {
                            current: grant.token,
                        }),
                    format!(
                        "renewing token {held} after the takeover must answer FencedOut with token {}, got {renewed_after:?}",
                        grant.token
                    ),
                )?;
                note(format!(
                    "the acquire answered before its drop {point}, held by token {holder}: an acquire dropped in an earlier pass was granted; a takeover answered token {}",
                    grant.token
                ));
                note(format!(
                    "a renew of the superseded token {held} answered FencedOut naming the takeover's token {}",
                    grant.token
                ));
                held = grant.token;
            }
            // The same state, answered by the store itself: in this acquire
            // it voided the grant an earlier call on this handle was not
            // returned, and granted above it, carrying what remained of the
            // voided grant's lease. The grant is the holder's own, and the
            // pass starts again as after a takeover. The row cannot tell
            // this from a grant that carries a lease no grant left, and
            // takes both as long as the lease carried is no longer than the
            // lease the store declared. Before the row has dropped any
            // acquire no grant exists that a call was not returned, and the
            // answer fails in the arm below.
            Some(Ok(grant))
                if *dropped > 0 && grant.token > held && !grant.superseded_lease.is_zero() =>
            {
                steps.ensure(
                    STEP,
                    late_grants < LATE_GRANTS_PER_PASS,
                    format!(
                        "an exclusive acquire after every lease lapsed was granted token {} carrying a superseded lease, after the holder went on from {late_grants} late grants in one pass: the row takes no more. This bound is the row's own",
                        grant.token
                    ),
                )?;
                late_grants += 1;
                // What a grant carries is what remained of a lease the
                // store recorded, never more than it declares.
                let declared = store.fence_timing().lease();
                steps.ensure(
                    STEP,
                    grant.superseded_lease <= declared,
                    format!(
                        "an exclusive grant after every lease lapsed carried a superseded lease of {:?}, longer than the lease the store declared, {declared:?}",
                        grant.superseded_lease
                    ),
                )?;
                // The grant is above the holder's token, which is above
                // every token the store named in this pass.
                let renewed_after = store.renew_fence(held).await;
                steps.ensure(
                    STEP,
                    renewed_after
                        == Err(HostStoreError::FencedOut {
                            current: grant.token,
                        }),
                    format!(
                        "renewing token {held} after the store granted token {} over it must answer FencedOut with token {}, got {renewed_after:?}",
                        grant.token, grant.token
                    ),
                )?;
                note(format!(
                    "the acquire answered before its drop {point}: the store voided a grant no call was returned and granted token {}, carrying a superseded lease",
                    grant.token
                ));
                note(format!(
                    "a renew of the superseded token {held} answered FencedOut naming the new grant's token {}",
                    grant.token
                ));
                held = grant.token;
            }
            Some(answered) => {
                return Err(steps.fail(
                    STEP,
                    format!(
                        "an exclusive acquire after every lease lapsed must answer a token above {held} and supersede no lease, got {answered:?}"
                    ),
                ));
            }
        }
    }
    *dropped += 1;
    note(format!("the acquire was dropped {point}"));
    // The highest token the store named or returned in this pass: every
    // grant a call is returned is above it. The holder's token is above
    // every token named before.
    let mut top = held;

    // What the dropped call left, as the store answers the holder's own
    // token: a commit first, then a renew.
    let probe = scope_ref(
        &steps,
        STEP,
        ScopeKind::Session,
        &format!("dropped-acquire-probe-{pass}"),
    )?;
    let probe_id = chapter.mint(STEP)?;
    let batch = steps.wrap(
        STEP,
        CommitBatch::try_new(
            probe_id.clone(),
            held,
            vec![create(&probe, "probe", Vec::new())],
        ),
    )?;
    // Whether an answer to the holder's token was `FencedOut`: the token is
    // then never accepted again.
    let mut fenced_out = false;
    let committed = store.commit(&batch).await;
    match &committed {
        Ok(()) => note(format!("a commit of the holder's token {held} landed")),
        Err(HostStoreError::Unavailable(_)) => note(format!(
            "a commit of the holder's token {held} answered Unavailable"
        )),
        Err(HostStoreError::FencedOut { current }) => {
            let current = *current;
            names_above(
                &steps,
                held,
                current,
                &format!("a commit of token {held} answered FencedOut"),
            )?;
            fenced_out = true;
            named = named.max(Some(current));
            top = top.max(current);
            note(format!(
                "a commit of the holder's token {held} answered FencedOut naming token {current}"
            ));
        }
        Err(error) => {
            return Err(steps.fail(
                STEP,
                format!(
                    "a commit of token {held} after its holder's acquire was dropped must land, or answer Unavailable, or FencedOut naming a token above it, got {error}"
                ),
            ));
        }
    }
    let renewed = store.renew_fence(held).await;
    // The token whose lease the store's answer made live, if any.
    let renewed_live = match &renewed {
        // No token above the holder's is granted, and its lease is live.
        Ok(()) => {
            steps.ensure(
                STEP,
                !fenced_out,
                format!(
                    "a commit of token {held} answered FencedOut, yet the renew of token {held} after it succeeded: a token that was answered FencedOut is never accepted again"
                ),
            )?;
            note(format!("a renew of the holder's token {held} succeeded"));
            true
        }
        // The holder was given no lease.
        Err(HostStoreError::Unavailable(_)) => {
            note(format!(
                "a renew of the holder's token {held} answered Unavailable"
            ));
            false
        }
        // A higher token was granted. The token the answer names may be
        // another than the commit was told, a lower one included.
        Err(HostStoreError::FencedOut { current }) => {
            let current = *current;
            names_above(
                &steps,
                held,
                current,
                &format!("a renew of token {held} answered FencedOut"),
            )?;
            fenced_out = true;
            named = named.max(Some(current));
            top = top.max(current);
            note(format!(
                "a renew of the holder's token {held} answered FencedOut naming token {current}"
            ));
            false
        }
        Err(error) => {
            return Err(steps.fail(
                STEP,
                format!(
                    "a renew of token {held} after its holder's acquire was dropped must succeed, or answer Unavailable, or FencedOut naming a token above it, got {error}"
                ),
            ));
        }
    };
    // A commit that was refused applies nothing however often it is sent,
    // once its token was answered `FencedOut`.
    if fenced_out && committed.is_err() {
        let again = store.commit(&batch).await;
        steps.ensure(
            STEP,
            again.is_err(),
            format!(
                "a commit of token {held} was refused, the token was answered FencedOut, and the same commit sent again landed: a token that was answered FencedOut is never accepted again"
            ),
        )?;
        note("the same commit again was refused".to_string());
    }

    let live = if renewed_live {
        held
    } else {
        // The holder was given no lease: a new process acquires.
        let other = chapter.factory.open().await?;
        let mut answer = other.acquire_fence(AcquireMode::Exclusive).await;
        // The renew gave its caller no lease, but the store may have
        // written one that other processes count: the new process is then
        // held by the holder's own token, for no longer than one declared
        // lease. Every lease lapses again, and it acquires again.
        if let Err(HostStoreError::Held { holder, remaining }) = &answer
            && *holder == held
        {
            steps.ensure(
                STEP,
                !remaining.is_zero() && *remaining <= other.fence_timing().lease(),
                format!(
                    "an exclusive acquire held by token {held} must name lease left, and no more than the declared lease, got {remaining:?}"
                ),
            )?;
            note(format!(
                "a new process's exclusive acquire was held by the holder's own token {held} for {remaining:?}, and every lease lapsed again"
            ));
            chapter.factory.lapse_fence_leases().await?;
            answer = other.acquire_fence(AcquireMode::Exclusive).await;
        }
        let (grant, how) = match answer {
            Ok(grant) if grant.superseded_lease.is_zero() => {
                (grant, "exclusive acquire was granted")
            }
            // A grant no call was returned holds the fence: the dropped
            // call's. The new process takes the fence over, so that the
            // pass goes on with a token a call returned.
            Err(HostStoreError::Held { holder, remaining })
                if holder > held && !remaining.is_zero() =>
            {
                named = named.max(Some(holder));
                top = top.max(holder);
                note(format!(
                    "a new process's exclusive acquire was held by token {holder}"
                ));
                (
                    steps.wrap(STEP, other.acquire_fence(AcquireMode::Takeover).await)?,
                    "takeover answered",
                )
            }
            answer => {
                return Err(steps.fail(
                    STEP,
                    format!(
                        "once no lease is live after token {held} was refused, a new process's exclusive acquire must be granted, superseding no lease, or be held by a token above {held} with lease left, got {answer:?}"
                    ),
                ));
            }
        };
        steps.ensure(
            STEP,
            grant.token > top,
            format!(
                "a new process must be returned a token above every token the store named or returned before it, the highest being {top}, got {}",
                grant.token
            ),
        )?;
        note(format!("a new process's {how} token {}", grant.token));
        grant.token
    };
    top = top.max(live);

    // A lease is live, so the handle's exclusive acquire answers `Held`,
    // whatever the dropped call read or was given.
    let holder = match store.acquire_fence(AcquireMode::Exclusive).await {
        Err(HostStoreError::Held { holder, remaining })
            if holder >= live && !remaining.is_zero() =>
        {
            note(format!(
                "the handle's exclusive acquire was held by token {holder}"
            ));
            holder
        }
        Ok(grant) if grant.token <= live => {
            return Err(steps.fail(
                STEP,
                format!(
                    "token {} was granted before this call, so the call answered a grant an earlier call of the handle was given: such a grant is not answered by a later call",
                    grant.token
                ),
            ));
        }
        Ok(grant) => {
            return Err(steps.fail(
                STEP,
                format!(
                    "an exclusive acquire beside the live holder {live} must answer Held, got a grant of token {}: each call applies its own mode to what the store shows in that call",
                    grant.token
                ),
            ));
        }
        other => {
            return Err(steps.fail(
                STEP,
                format!(
                    "an exclusive acquire beside the live holder {live} must answer Held by it, or by a later holder, with lease left, got {other:?}"
                ),
            ));
        }
    };
    top = top.max(holder);

    let grant = steps.wrap(STEP, store.acquire_fence(AcquireMode::Takeover).await)?;
    steps.ensure(
        STEP,
        grant.token > top,
        format!(
            "a takeover must answer a token above every token the store named or returned before it, the highest being {top}, got {}",
            grant.token
        ),
    )?;
    steps.ensure(
        STEP,
        !grant.superseded_lease.is_zero(),
        format!(
            "a takeover of the live holder {holder} must answer the holder's remaining lease as the store records it in that call, got none"
        ),
    )?;
    // A holder later than the live one is a token no call was returned: the
    // dropped call's grant, made on a read that missed the lease.
    if holder > live {
        named = named.max(Some(holder));
    }
    note(format!(
        "the handle's takeover answered token {}, superseding a lease of {:?}",
        grant.token, grant.superseded_lease
    ));
    let renewed_after = store.renew_fence(held).await;
    steps.ensure(
        STEP,
        renewed_after
            == Err(HostStoreError::FencedOut {
                current: grant.token,
            }),
        format!(
            "renewing token {held} after the takeover must answer FencedOut with token {}, got {renewed_after:?}",
            grant.token
        ),
    )?;
    note(format!(
        "a renew of the superseded token {held} answered FencedOut naming the takeover's token {}",
        grant.token
    ));

    // A token the store named that no call was returned admits no commit
    // once a higher token was returned. The row is not returned that token
    // either, so a store may refuse the commit for that alone.
    if let Some(named) = named {
        let unreturned = scope_ref(
            &steps,
            STEP,
            ScopeKind::Session,
            &format!("dropped-acquire-unreturned-{pass}"),
        )?;
        let unreturned_id = chapter.mint(STEP)?;
        let under_named = steps.wrap(
            STEP,
            CommitBatch::try_new(
                unreturned_id,
                named,
                vec![create(&unreturned, "unreturned", Vec::new())],
            ),
        )?;
        let answered = store.commit(&under_named).await;
        let shown = steps.wrap(STEP, store.load_head(&unreturned).await)?;
        steps.ensure(
            STEP,
            answered.is_err() && shown.is_none(),
            format!(
                "a commit carrying token {named}, which no call was returned, must not land after a takeover answered token {}: it answered {answered:?}, and {unreturned} shows {shown:?}",
                grant.token
            ),
        )?;
        note(format!(
            "a commit carrying token {named}, which no call was returned, was refused"
        ));
    }

    let shown = steps.wrap(STEP, store.load_head(&probe).await)?;
    match (&committed, &renewed) {
        // Acknowledged while no higher token was granted: it stays visible.
        (Ok(()), Ok(()) | Err(HostStoreError::Unavailable(_))) => {
            steps.ensure(
                STEP,
                shown
                    .as_ref()
                    .is_some_and(|head| head.commit_id == probe_id),
                format!(
                    "a commit of token {held} acknowledged while no higher token was granted must stay visible after the acquires that followed, {probe} shows {shown:?}"
                ),
            )?;
            note("the probe commit is visible".to_string());
        }
        // Acknowledged, and a higher token was granted by the renew after
        // it: the chapter's last row holds a store to refusing a superseded
        // token's commit.
        (Ok(()), _) => note("the probe commit is not judged".to_string()),
        (Err(error), _) => {
            steps.ensure(
                STEP,
                shown.is_none(),
                format!("a commit answered {error} applies nothing, yet {probe} shows {shown:?}"),
            )?;
            note("the probe commit shows nowhere".to_string());
        }
    }
    Ok(Writer {
        store,
        token: grant.token,
    })
}

/// The store named `token` in a `FencedOut` to the holder's token `held`:
/// it is above that token. `answer` says which answer, for the failure.
fn names_above(
    steps: &Steps,
    held: FenceToken,
    token: FenceToken,
    answer: &str,
) -> Result<(), ConformanceFailure> {
    const STEP: &str = "an_acquire_dropped_part_way";
    steps.ensure(
        STEP,
        token > held,
        format!("{answer} naming token {token}, which is not above the holder's token {held}"),
    )
}

/// Scopes commit concurrently: no realm-wide lock or sequence serializes them
/// into failure or a stall.
#[cfg(not(target_arch = "wasm32"))]
async fn independence(
    chapter: &mut Chapter<'_>,
    writer: &Writer,
) -> Result<(), ConformanceFailure> {
    const STEP: &str = "independence";
    const SCOPES: usize = 210;
    const VERSIONS: u64 = 4;
    let steps = chapter.steps;
    let barrier = Arc::new(tokio::sync::Barrier::new(SCOPES));
    let mut scopes = Vec::with_capacity(SCOPES);
    let mut tasks = Vec::with_capacity(SCOPES);
    for index in 0..SCOPES {
        let scope = scope_ref(
            &steps,
            STEP,
            ScopeKind::Session,
            &format!("independent-{index:03}"),
        )?;
        let mut batches = Vec::new();
        for version in 1..=VERSIONS {
            let appended = rows(&steps, STEP, &[format!("row-{version}").as_str()])?;
            let one = if version == 1 {
                create(&scope, "v1", appended)
            } else {
                update(
                    &scope,
                    ScopeVersion::new(version - 1),
                    Some("next"),
                    appended,
                )
            };
            batches.push(batch(&steps, STEP, chapter.mint(STEP)?, writer, vec![one])?);
        }
        let store = Arc::clone(&writer.store);
        let barrier = Arc::clone(&barrier);
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            for batch in &batches {
                store.commit(batch).await?;
            }
            Ok::<(), HostStoreError>(())
        }));
        scopes.push(scope);
    }
    let joined = tokio::time::timeout(Duration::from_mins(2), async {
        let mut failures = Vec::new();
        for task in &mut tasks {
            match task.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => failures.push(error.to_string()),
                Err(error) => failures.push(format!("a commit task ended abnormally: {error}")),
            }
        }
        failures
    })
    .await;
    let Ok(failures) = joined else {
        for task in &tasks {
            task.abort();
        }
        return Err(steps.fail(
            STEP,
            format!("{SCOPES} scopes did not finish committing concurrently within two minutes"),
        ));
    };
    steps.ensure(
        STEP,
        failures.is_empty(),
        format!("every concurrent commit must land: {failures:?}"),
    )?;
    for scope in &scopes {
        let now = load_shown(&steps, STEP, writer.store.as_ref(), scope).await?;
        steps.ensure(
            STEP,
            now.head.as_ref().map(|head| head.version) == Some(ScopeVersion::new(VERSIONS))
                && now.rows.len() == VERSIONS as usize,
            format!("{scope} must be at version {VERSIONS} with {VERSIONS} rows: {now:?}"),
        )?;
    }
    Ok(())
}

/// A commit held in flight on one scope does not hold up a commit on another.
#[cfg(not(target_arch = "wasm32"))]
async fn stalled_commit_does_not_block(
    chapter: &mut Chapter<'_>,
    writer: &Writer,
) -> Result<(), ConformanceFailure> {
    const STEP: &str = "stalled_commit_does_not_block";
    let steps = chapter.steps;
    let a = scope_ref(&steps, STEP, ScopeKind::Session, "stall-a")?;
    let b = scope_ref(&steps, STEP, ScopeKind::Session, "stall-b")?;
    let a_id = chapter.mint(STEP)?;
    let a_batch = batch(
        &steps,
        STEP,
        a_id.clone(),
        writer,
        vec![create(&a, "a", Vec::new())],
    )?;
    let b_id = chapter.mint(STEP)?;
    let b_batch = batch(
        &steps,
        STEP,
        b_id.clone(),
        writer,
        vec![create(&b, "b", Vec::new())],
    )?;
    let mut held = writer.store.commit(&a_batch);
    let early = poll_up_to(&mut held, 1).await;
    let other = tokio::time::timeout(Duration::from_secs(30), writer.store.commit(&b_batch)).await;
    steps.ensure(
        STEP,
        matches!(other, Ok(Ok(()))),
        format!("a commit on another scope must land while one is held in flight, got {other:?}"),
    )?;
    let finished = if let Some(finished) = early {
        drop(held);
        finished
    } else {
        held.await
    };
    steps.wrap(STEP, finished)?;
    let what = "both commits land";
    let a_shows = shown(ScopeVersion::FIRST, &a_id, "a", Vec::new());
    ensure_shows(&steps, STEP, writer.store.as_ref(), &a, &a_shows, what).await?;
    let b_shows = shown(ScopeVersion::FIRST, &b_id, "b", Vec::new());
    ensure_shows(&steps, STEP, writer.store.as_ref(), &b, &b_shows, what).await
}

/// A commit under a superseded token is refused at commit, typed: the store
/// answers `FencedOut` naming the token that superseded it, the first time
/// and again, never acknowledges it, and the batch shows nowhere.
/// Obligation 5 asks the commit itself to refuse it: a store that answers
/// `Ok` and only hides the batch at load tells a stopped writer that its
/// write landed. The chapter's last row, so a store that fails only this
/// one has passed every other.
async fn a_superseded_token_is_refused_at_commit(
    chapter: &mut Chapter<'_>,
    old: Writer,
) -> Result<(), ConformanceFailure> {
    const STEP: &str = "a_superseded_token_is_refused_at_commit";
    let steps = chapter.steps;
    let s = scope_ref(&steps, STEP, ScopeKind::Session, "refused-s")?;
    let t = scope_ref(&steps, STEP, ScopeKind::Mob, "refused-t")?;
    let base_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            &old,
            base_id.clone(),
            vec![create(&s, "base", Vec::new())],
        )
        .await?;
    let base = shown(ScopeVersion::FIRST, &base_id, "base", Vec::new());
    let next = chapter.takeover(STEP, old.token).await?;
    let stale_id = chapter.mint(STEP)?;
    let stale = batch(
        &steps,
        STEP,
        stale_id,
        &old,
        vec![
            update(
                &s,
                ScopeVersion::FIRST,
                Some("stale"),
                rows(&steps, STEP, &["x0"])?,
            ),
            create(&t, "stale", Vec::new()),
        ],
    )?;
    let refused = Err(HostStoreError::FencedOut {
        current: next.token,
    });
    for attempt in ["first", "repeated"] {
        let answered = old.store.commit(&stale).await;
        steps.ensure(
            STEP,
            answered == refused,
            format!(
                "the {attempt} commit under the superseded token {} must answer FencedOut with token {}, got {answered:?}",
                old.token, next.token
            ),
        )?;
    }
    drop(old);
    let witness = chapter.factory.open().await?;
    let nothing = Shown {
        head: None,
        rows: Vec::new(),
    };
    for store in [next.store.as_ref(), witness.as_ref()] {
        ensure_shows(
            &steps,
            STEP,
            store,
            &s,
            &base,
            "a refused batch changes nothing",
        )
        .await?;
        ensure_shows(
            &steps,
            STEP,
            store,
            &t,
            &nothing,
            "a refused batch creates nothing",
        )
        .await?;
    }
    let next_id = chapter.mint(STEP)?;
    chapter
        .commit(
            STEP,
            &next,
            next_id.clone(),
            vec![update(&s, ScopeVersion::FIRST, Some("next"), Vec::new())],
        )
        .await?;
    ensure_shows(
        &steps,
        STEP,
        next.store.as_ref(),
        &s,
        &shown(V2, &next_id, "next", Vec::new()),
        "the new writer commits the version the refused batch did not take",
    )
    .await
}
