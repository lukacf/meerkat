//! Core presents a fence token only on the handle whose acquire returned it.
//!
//! A host store may bind a token to the handle that was returned it: it
//! serves a commit or a renew of the current token on that handle, and
//! refuses it on any other as `Invalid`. A commit it may refuse so under any
//! token the handle was not returned, a superseded one included; a renew of
//! a superseded token answers `FencedOut` on every handle. A realm holds one
//! handle for its life, and every token it presents comes from an acquire it
//! made on that handle: the open's, and the acquires of each re-acquire of a
//! stopped writer. A realm that is opened again acquires again, on a handle
//! of its own.

use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

use async_trait::async_trait;
use meerkat_core::host_store::{
    CommitBatch, CommitId, FenceGrant, FenceToken, HeadPage, HostStore, Row, RowIndex, ScopeName,
    ScopeRef, ScopeUpdate, ScopeVersion, VersionedHead,
};

use super::*;

/// What a call presents its token for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Presents {
    Renew,
    Commit,
}

/// One handle on a [`TestHost`] that serves a commit or a renew only for a
/// token its own acquire returned. A commit under a token it was not
/// returned it refuses as `Invalid`, whatever the token. A renew of such a
/// token it refuses as `Invalid` while no higher token is granted, and
/// leaves to the store once one is: the store then answers `FencedOut`, on
/// this handle as on any.
struct OwnHandle {
    host: Arc<TestHost>,
    /// The tokens this handle's acquires returned.
    returned: Mutex<BTreeSet<u64>>,
    /// Commits and renews that carried a token this handle was returned.
    own: AtomicU64,
    /// Commits and renews that carried a token it was not returned.
    foreign: AtomicU64,
}

impl OwnHandle {
    fn on(host: &Arc<TestHost>) -> Arc<Self> {
        Arc::new(Self {
            host: Arc::clone(host),
            returned: Mutex::new(BTreeSet::new()),
            own: AtomicU64::new(0),
            foreign: AtomicU64::new(0),
        })
    }

    fn own(&self) -> u64 {
        self.own.load(Ordering::SeqCst)
    }

    fn foreign(&self) -> u64 {
        self.foreign.load(Ordering::SeqCst)
    }

    /// A commit or a renew presents `token` on this handle.
    fn presented(&self, token: FenceToken, call: Presents) -> Result<(), HostStoreError> {
        if self.returned.lock().unwrap().contains(&token.get()) {
            self.own.fetch_add(1, Ordering::SeqCst);
            return Ok(());
        }
        self.foreign.fetch_add(1, Ordering::SeqCst);
        if call == Presents::Renew && self.host.token() > token.get() {
            // A renew of a superseded token: the store names the current
            // token on every handle.
            return Ok(());
        }
        Err(HostStoreError::Invalid(format!(
            "this handle was not returned token {token}"
        )))
    }
}

#[async_trait]
impl HostStore for OwnHandle {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        let grant = self.host.acquire_fence(mode).await?;
        self.returned.lock().unwrap().insert(grant.token.get());
        Ok(grant)
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        self.presented(token, Presents::Renew)?;
        self.host.renew_fence(token).await
    }

    fn fence_timing(&self) -> FenceTiming {
        self.host.fence_timing()
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        self.host.load_head(scope).await
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        self.host.list_heads(kind, after, limit).await
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        self.host.read_rows(scope, from, limit).await
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        self.presented(batch.fence(), Presents::Commit)?;
        self.host.commit(batch).await
    }
}

/// A host whose acquires go to one handle and whose commits and renews go to
/// another: what a store sees of a writer that presents a token on a handle
/// that was not returned it.
struct Crossed {
    acquires: Arc<OwnHandle>,
    rest: Arc<OwnHandle>,
}

#[async_trait]
impl HostStore for Crossed {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        self.acquires.acquire_fence(mode).await
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        self.rest.renew_fence(token).await
    }

    fn fence_timing(&self) -> FenceTiming {
        self.rest.fence_timing()
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        self.rest.load_head(scope).await
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        self.rest.list_heads(kind, after, limit).await
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        self.rest.read_rows(scope, from, limit).await
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        self.rest.commit(batch).await
    }
}

/// A 1 s renew interval on a 3 s lease, as the other rows of a re-acquire
/// use.
fn fast_host() -> Arc<TestHost> {
    let timing = FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(3)).unwrap();
    Arc::new(TestHost::with_timing(timing))
}

async fn open_on(
    handle: Arc<dyn HostStore>,
    acquire: AcquireMode,
) -> (Arc<SpiRealm>, SpiRuntimeStore) {
    let config = SpiRealmConfig {
        acquire,
        renew_timeout: Duration::from_secs(1),
        ..SpiRealmConfig::default()
    };
    let realm = SpiRealm::open(handle, config).await.expect("realm opens");
    let store = SpiRuntimeStore::open(Arc::clone(&realm))
        .await
        .expect("store opens");
    (realm, store)
}

async fn write(store: &SpiRuntimeStore, name: &str) -> Result<(), RuntimeStoreError> {
    store
        .persist_input_state(
            &LogicalRuntimeId::new(name),
            &persistable(StoredInputState::new_accepted(InputId::new())),
        )
        .await
}

// The realm's open, its commits, its renews, the re-acquire of a stopped
// writer (the exclusive acquire, the takeover of its own lease and the renew
// of the new token) and a second open by takeover: every commit and every
// renew carries a token that the handle it goes to was returned, so a store
// that serves no other never refuses one. The first realm then hears on its
// own handle that its token is superseded.
#[tokio::test(start_paused = true)]
async fn core_presents_a_token_only_on_the_handle_that_was_returned_it() {
    let host = fast_host();
    let first = OwnHandle::on(&host);
    let (realm, store) = open_on(Arc::clone(&first) as _, AcquireMode::Exclusive).await;
    assert_eq!(realm.fence().get(), 1);
    write(&store, "opened")
        .await
        .expect("a write under token 1");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(
        realm.lease_is_live(),
        "two renews of token 1 kept the lease"
    );

    // One renew fails at 3 s: the writer stops, and acquires again at 4 s.
    host.faults.lock().unwrap().renew_unavailable = 1;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(
        realm.realm_poisoned().is_none(),
        "{:?}",
        realm.realm_poisoned()
    );
    assert!(realm.lease_is_live(), "the writer resumed");
    assert_eq!(
        realm.fence().get(),
        2,
        "under the token its takeover returned"
    );
    write(&store, "resumed")
        .await
        .expect("a write under token 2");

    // The realm is opened again, by a takeover on a handle of its own.
    let second = OwnHandle::on(&host);
    let (again, again_store) = open_on(Arc::clone(&second) as _, AcquireMode::Takeover).await;
    assert_eq!(again.fence().get(), 3);
    write(&again_store, "reopened")
        .await
        .expect("a write under token 3");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(again.lease_is_live());
    let lost = realm
        .realm_poisoned()
        .expect("the first realm heard that its token is superseded");
    assert!(lost.contains("fenced out"), "{lost}");

    assert_eq!(
        (first.foreign(), second.foreign()),
        (0, 0),
        "no commit and no renew carried a token its handle was not returned"
    );
    assert!(
        first.own() >= 6 && second.own() >= 3,
        "the handles saw the realms' commits and renews: {} and {}",
        first.own(),
        second.own()
    );
}

/// A batch under `token` that creates one record scope named `name`.
fn creating(token: FenceToken, name: &str) -> CommitBatch {
    let scope = ScopeRef::new(
        ScopeKind::Record,
        ScopeName::try_new(format!("own-handle-{name}")).expect("a scope name"),
    );
    CommitBatch::try_new(
        CommitId::try_new(format!("own-handle-{name}")).expect("a commit id"),
        token,
        vec![ScopeUpdate {
            scope,
            previous: None,
            next: ScopeVersion::FIRST,
            head: Some(b"head".to_vec()),
            append: Vec::new(),
            truncate_after: None,
            drop_before: None,
            delete: false,
        }],
    )
    .expect("a well formed batch")
}

// What the handle above does with a token it was not returned, so that the
// row before it means something. A renew of the current token on another
// handle is refused as `Invalid`; once a higher token is granted, the same
// renew answers `FencedOut` naming it, on either handle. A commit binds to
// its handle whatever the token: under the superseded token it answers
// `FencedOut` on the handle that was returned it and `Invalid` on the other,
// and under the current one it is refused on the handle that was not
// returned it and lands on the one that was. And a realm whose commits reach
// the store through another handle than its acquires cannot write: its
// first commit is refused.
#[tokio::test(start_paused = true)]
async fn a_token_presented_on_another_handle_is_refused() {
    let host = fast_host();
    let first = OwnHandle::on(&host);
    let other = OwnHandle::on(&host);
    let one = first
        .acquire_fence(AcquireMode::Exclusive)
        .await
        .expect("the first handle acquires")
        .token;
    assert_eq!(first.renew_fence(one).await, Ok(()));
    assert!(
        matches!(
            other.renew_fence(one).await,
            Err(HostStoreError::Invalid(_))
        ),
        "the current token on a handle that was not returned it"
    );
    let two = other
        .acquire_fence(AcquireMode::Takeover)
        .await
        .expect("the other handle takes over")
        .token;
    for handle in [&first, &other] {
        assert_eq!(
            handle.renew_fence(one).await,
            Err(HostStoreError::FencedOut { current: two }),
            "a renew of a superseded token answers FencedOut on every handle"
        );
    }
    assert_eq!((first.foreign(), other.foreign()), (0, 2));

    assert_eq!(
        first.commit(&creating(one, "superseded-own")).await,
        Err(HostStoreError::FencedOut { current: two }),
        "a commit under a superseded token on the handle that was returned it"
    );
    assert!(
        matches!(
            other.commit(&creating(one, "superseded-other")).await,
            Err(HostStoreError::Invalid(_))
        ),
        "a commit under a superseded token on a handle that was not returned it"
    );
    assert!(
        matches!(
            first.commit(&creating(two, "current-other")).await,
            Err(HostStoreError::Invalid(_))
        ),
        "a commit under the current token on a handle that was not returned it"
    );
    assert_eq!(other.commit(&creating(two, "current-own")).await, Ok(()));
    assert_eq!(host.commit_count(), 1, "one batch landed");
    assert_eq!((first.foreign(), other.foreign()), (1, 3));

    let host = fast_host();
    let acquires = OwnHandle::on(&host);
    let rest = OwnHandle::on(&host);
    let crossed = Arc::new(Crossed {
        acquires: Arc::clone(&acquires),
        rest: Arc::clone(&rest),
    });
    let (realm, store) = open_on(crossed, AcquireMode::Exclusive).await;
    assert_eq!(realm.fence().get(), 1);
    let refused = write(&store, "crossed").await;
    assert!(
        refused.is_err(),
        "a commit on a handle that was not returned token 1: {refused:?}"
    );
    assert!(rest.foreign() >= 1);
    assert_eq!(host.commit_count(), 0, "nothing landed");
}
