//! Store factories: how the conformance chapters obtain store handles.
//!
//! Every chapter takes a factory instead of a store handle so the suite can
//! model a process restart: calling [`SessionStoreFactory::open`] again must
//! return a **new handle over the same underlying storage**. For persistent
//! backends (SQLite file, JSONL directory, a remote dataset) that means a
//! fresh client over the same durable medium; for deliberately non-persistent
//! backends (pure in-memory stores) returning a handle that shares state
//! (e.g. a clone of one `Arc`) is the correct model.
//!
//! Chapters assume the factory's underlying storage starts **empty** (or at
//! least free of sessions colliding with freshly minted `SessionId`s — all
//! fixtures mint fresh ids). Use one factory per chapter invocation for the
//! cleanest failure isolation.
//!
//! On wasm32 the factory traits (like the `meerkat-core` store traits they
//! hand out) run under `async_trait(?Send)`.

use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::host_store::HostStore;
use meerkat_core::{ArtifactStore, BlobStore, SessionStore};

use crate::failure::ConformanceFailure;

/// Produces handles to one underlying session-store storage.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SessionStoreFactory: Send + Sync {
    /// Open a store handle over this factory's underlying storage.
    ///
    /// The first call opens (and may initialize) the storage; each subsequent
    /// call must return a NEW handle over the SAME storage — this is how the
    /// restart-survival steps model a process restart.
    async fn open(&self) -> Result<Arc<dyn SessionStore>, ConformanceFailure>;
}

/// Produces handles to one underlying blob-store storage.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait BlobStoreFactory: Send + Sync {
    /// Open a blob-store handle over this factory's underlying storage.
    /// Same reopen contract as [`SessionStoreFactory::open`].
    async fn open(&self) -> Result<Arc<dyn BlobStore>, ConformanceFailure>;
}

/// Produces handles to one underlying artifact-store storage.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait ArtifactStoreFactory: Send + Sync {
    /// Open an artifact-store handle over this factory's underlying storage.
    /// Same reopen contract as [`SessionStoreFactory::open`].
    async fn open(&self) -> Result<Arc<dyn ArtifactStore>, ConformanceFailure>;
}

/// Where the host store chapter's row "an acquire dropped part way" drops the
/// acquire it started ([`HostStoreFactory::further_acquire_drops`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AcquireDrop {
    /// At the acquire's first wait: the row polls it once. An acquire that
    /// answers at that poll is not dropped.
    FirstWait,
    /// At the wait after this many wakes: the row polls the acquire again
    /// each time the store wakes it, and drops it where it waits after the
    /// last of them. `AfterWakes(0)` is the first wait.
    AfterWakes(u32),
    /// After this long, the way Core's timeout drops it: the row polls the
    /// acquire as the store wakes it until the time is up. It takes a Tokio
    /// timer, so it does not exist on wasm32.
    #[cfg(not(target_arch = "wasm32"))]
    After(std::time::Duration),
}

impl std::fmt::Display for AcquireDrop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FirstWait => f.write_str("at its first wait"),
            Self::AfterWakes(1) => f.write_str("after 1 wake"),
            Self::AfterWakes(wakes) => write!(f, "after {wakes} wakes"),
            #[cfg(not(target_arch = "wasm32"))]
            Self::After(time) => write!(f, "after {time:?}"),
        }
    }
}

/// Produces handles to one host store realm, for the host store chapter.
///
/// Each [`HostStoreFactory::open`] call stands for a new process: a new
/// handle over the SAME realm, holding nothing of the handles before it. The
/// chapter kills a "process" by dropping its handle (and any commit it has in
/// flight) and opens another; the realm outlives every handle. For a remote
/// backend that is a new client over the same dataset; for the in-memory
/// reference store it is another handle on one shared instance. A process
/// that stopped also acquires the fence again on its own handle, as Core's
/// writer does after a failed renew, and must then load and list what other
/// handles committed meanwhile. One row drops such an acquire part way, as
/// Core drops one at its timeout, and acquires again on the same handle.
///
/// The realm starts empty: no scopes and no fence token acquired.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait HostStoreFactory: Send + Sync {
    /// Open a new handle over this factory's realm.
    async fn open(&self) -> Result<Arc<dyn HostStore>, ConformanceFailure>;

    /// Let every recorded fence lease in the realm run out, as if the lease
    /// ([`HostStore::fence_timing`]) had passed with no renew: advance the
    /// store's clock, or wait the lease out.
    async fn lapse_fence_leases(&self) -> Result<(), ConformanceFailure>;

    /// Fold the realm's batches now, for a store that resolves two batches
    /// at one version only when it folds them (compaction): the chapter's
    /// conflict row runs it between and after the pair. The default does
    /// nothing; a store with no fold to run proves its conflict listing in
    /// its own tests.
    async fn fold_now(&self) -> Result<(), ConformanceFailure> {
        Ok(())
    }

    /// Further points at which the chapter's row "an acquire dropped part
    /// way" drops an acquire, after the one every store gets: the acquire's
    /// first wait ([`AcquireDrop::FirstWait`]). The row runs once more for
    /// each point, in order, and each run lets every lease lapse once more
    /// (twice for a store whose refused renew leaves a lease that other
    /// processes count, and once more where a grant of an earlier dropped
    /// acquire holds the fence before the drop point).
    ///
    /// The default names none, and the row then costs a store what it did:
    /// one pass, at the acquire's first wait. But an acquire that first
    /// waits before it has read or written anything is dropped there with
    /// nothing kept, and the row sees no part of what its handle keeps of an
    /// acquire that got further. A store whose acquire takes several store
    /// calls names the points where that acquire stands between them: after
    /// a number of wakes, or after a time on its own backend.
    fn further_acquire_drops(&self) -> Vec<AcquireDrop> {
        Vec::new()
    }

    /// One line for each answer the row "an acquire dropped part way" took
    /// from the store, as it takes it: where the acquire was dropped, what
    /// the holder's own token was answered, who held the fence next. A pass
    /// says nothing else about the path the row took. The default prints
    /// the line to standard error, where a test run shows it with
    /// `--nocapture`. On wasm32 standard error leads nowhere a test shows:
    /// a factory there keeps the lines itself.
    fn row_note(&self, row: &'static str, line: &str) {
        eprintln!("{row}: {line}");
    }
}

/// Adapter turning an async closure into a [`SessionStoreFactory`].
pub struct FnSessionStoreFactory<F>(F);

impl<F> FnSessionStoreFactory<F> {
    pub fn new(open: F) -> Self {
        Self(open)
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl<F, Fut> SessionStoreFactory for FnSessionStoreFactory<F>
where
    F: Fn() -> Fut + Send + Sync,
    Fut: Future<Output = Result<Arc<dyn SessionStore>, ConformanceFailure>> + Send,
{
    async fn open(&self) -> Result<Arc<dyn SessionStore>, ConformanceFailure> {
        (self.0)().await
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl<F, Fut> SessionStoreFactory for FnSessionStoreFactory<F>
where
    F: Fn() -> Fut + Send + Sync,
    Fut: Future<Output = Result<Arc<dyn SessionStore>, ConformanceFailure>>,
{
    async fn open(&self) -> Result<Arc<dyn SessionStore>, ConformanceFailure> {
        (self.0)().await
    }
}

/// Adapter turning an async closure into a [`BlobStoreFactory`].
pub struct FnBlobStoreFactory<F>(F);

impl<F> FnBlobStoreFactory<F> {
    pub fn new(open: F) -> Self {
        Self(open)
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl<F, Fut> BlobStoreFactory for FnBlobStoreFactory<F>
where
    F: Fn() -> Fut + Send + Sync,
    Fut: Future<Output = Result<Arc<dyn BlobStore>, ConformanceFailure>> + Send,
{
    async fn open(&self) -> Result<Arc<dyn BlobStore>, ConformanceFailure> {
        (self.0)().await
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl<F, Fut> BlobStoreFactory for FnBlobStoreFactory<F>
where
    F: Fn() -> Fut + Send + Sync,
    Fut: Future<Output = Result<Arc<dyn BlobStore>, ConformanceFailure>>,
{
    async fn open(&self) -> Result<Arc<dyn BlobStore>, ConformanceFailure> {
        (self.0)().await
    }
}

/// Adapter turning an async closure into an [`ArtifactStoreFactory`].
pub struct FnArtifactStoreFactory<F>(F);

impl<F> FnArtifactStoreFactory<F> {
    pub fn new(open: F) -> Self {
        Self(open)
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl<F, Fut> ArtifactStoreFactory for FnArtifactStoreFactory<F>
where
    F: Fn() -> Fut + Send + Sync,
    Fut: Future<Output = Result<Arc<dyn ArtifactStore>, ConformanceFailure>> + Send,
{
    async fn open(&self) -> Result<Arc<dyn ArtifactStore>, ConformanceFailure> {
        (self.0)().await
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl<F, Fut> ArtifactStoreFactory for FnArtifactStoreFactory<F>
where
    F: Fn() -> Fut + Send + Sync,
    Fut: Future<Output = Result<Arc<dyn ArtifactStore>, ConformanceFailure>>,
{
    async fn open(&self) -> Result<Arc<dyn ArtifactStore>, ConformanceFailure> {
        (self.0)().await
    }
}
