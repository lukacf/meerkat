//! The blob stores of one host, by mob.
//!
//! A launch has one blob store, and before a host served a mob beside its
//! launch mob every session of the launch kept its blobs there. A blob is
//! read by its address, which is its content's, so one store for every mob
//! lets a reader of one mob's store read another mob's blob by an address
//! it knows. A mob the host created beside its launch mob therefore has a
//! store of its own, and the launch's store never holds a blob of that
//! mob's members.
//!
//! [`HostBlobStores`] is that set: the launch's store, and one store for
//! each mob the host created, made the first time that mob writes a blob.
//! Its Core face ([`HostBlobStores::core`]) is the store the launch gives
//! the session service, the runtime machine and the job runtime: it is the
//! launch's store, and it answers a mob's own store when it is asked for
//! one ([`BlobStore::store_of_mob`]). The holders ask by the session's
//! typed member binding, so which store a session uses is decided by a
//! fact the session already holds, and nothing here records it.
//!
//! Which mob's store the members of a mob use is asked of the launch's own
//! record ([`PrivateOwners::store_home_of`]), which decides by what the
//! launch said and by recorded creations: the launch mob, every mob its
//! members made and a mob no member and no host made use the launch's
//! store; a mob the host created, and every mob its members made, use that
//! mob's own. The members of a mob the record has not decided yet use the
//! launch's store, as every mob did before a host kept a mob's blobs
//! apart, through a store that asks the record at each read and write
//! ([`UndecidedMobBlobStore`]): their sessions are built and run as
//! before, and from the moment the record decides their reads and writes
//! go where it says.
//!
//! A mob's store has no lifecycle of its own. It lies in the directory the
//! launch keeps for that mob ([`HostedMobState`], the piece [`BLOBS`]), is
//! made by the mob's first write and is read as empty while nothing was
//! written. Nothing here removes a file. When the mob is gone, or a mob is
//! about to be created under its id, the mob's store is closed and its
//! handle dropped ([`HostBlobStores::forget_mob`]): it takes no write from
//! then on, and the one release of the mob's directory takes the files
//! away.
//!
//! A read of a host-created mob that does not find a blob in the mob's own
//! store reads the launch's ([`ReadsThroughToTheLaunch`]). Before a host
//! kept a mob's blobs apart every mob wrote the launch's store, and what
//! such a mob wrote there is still read by it: nothing is moved. Reads
//! only: a write and a delete of the mob reach its own store alone. So a
//! member of a host-created mob reads a blob of the launch's store by its
//! address, as every mob did before, while the launch's readers and
//! another host-created mob's read nothing of this mob's own store. A
//! closed store reads nothing, of its own or of the launch's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, PoisonError};

use async_trait::async_trait;
use bytes::Bytes;
use meerkat_core::{
    BlobAddressAttestation, BlobId, BlobPayload, BlobRef, BlobStore, BlobStoreError,
};

use crate::blob_store::{
    Base64BlobStoreAdapter, BinaryBlobPayload, BinaryBlobStore, BinaryBlobStoreAdapter,
    ObjectStoreBlobStore,
};
use crate::hosted_mob_state::{BLOBS, HostedMobState};
use crate::private_owners::{PrivateOwners, StoreHome};

/// Where the stores of the mobs a host created are kept.
enum HostedRoot {
    /// Where the launch keeps the directory of each such mob
    /// ([`HostBlobStores::keep_where_the_launch_keeps_a_mobs_stores`]), in
    /// that mob's `blobs`: the launch's store is a directory of the host
    /// too.
    OfTheLaunch,
    /// In this process's memory: the launch's store is in memory.
    Memory,
    /// Nowhere of the host's: the launch's store was given by the
    /// embedder, and a place beside it cannot be derived. A mob the host
    /// created uses the store the embedder's answers for it
    /// ([`BlobStore::store_of_mob`]), and where it answers none, the
    /// embedder's store itself: that answer says the store keeps the
    /// mob's blobs itself, as it did before a host kept a mob's blobs
    /// apart.
    None,
}

/// The two faces of one mob's own store.
#[derive(Clone)]
struct HostedMobBlobs {
    binary: Arc<dyn BinaryBlobStore>,
    core: Arc<dyn BlobStore>,
    /// The store itself, where the host made it: what is closed when the
    /// mob is forgotten. `None` for a store the embedder's answers.
    own: Option<Arc<HostedMobBlobStore>>,
}

struct Inner {
    /// The launch's store.
    launch: Arc<dyn BlobStore>,
    hosted_root: HostedRoot,
    /// Where the launch keeps the directories of the mobs it creates, once
    /// the launch that owns these stores said it
    /// ([`HostBlobStores::keep_where_the_launch_keeps_a_mobs_stores`]);
    /// `Some(None)` for a launch that keeps them nowhere.
    place: OnceLock<Option<HostedMobState>>,
    /// The launch's record of its mobs, once the launch that owns these
    /// stores named it ([`HostBlobStores::follow`]).
    owners: OnceLock<PrivateOwners>,
    /// The stores of the mobs the host created that were asked for, by mob
    /// id: handles, not facts. A mob's entry is dropped when the mob is
    /// released, and a later mob of the id gets a new one.
    hosted: std::sync::Mutex<BTreeMap<String, HostedMobBlobs>>,
}

/// The blob stores of one host, by mob: the launch's store, and one store
/// for each mob the host creates beside its launch mob, made by that mob's
/// first write.
///
/// A composition makes the set over its launch's store
/// ([`Self::over_directory`], [`Self::in_memory`]), gives its session
/// service and its runtime machine the Core face ([`Self::core`]) and gives
/// the launch the set itself
/// ([`MobBootstrapSpec::with_host_blob_stores`](crate::MobBootstrapSpec::with_host_blob_stores)).
/// The sessions of the members of a mob the host creates then read and
/// write that mob's own store, and a read that finds no blob there reads
/// the launch's. A launch that is given no set keeps every mob's blobs in
/// its one store.
#[derive(Clone)]
pub struct HostBlobStores {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for HostBlobStores {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostBlobStores").finish_non_exhaustive()
    }
}

impl HostBlobStores {
    fn new(launch: Arc<dyn BlobStore>, hosted_root: HostedRoot) -> Self {
        Self {
            inner: Arc::new(Inner {
                launch,
                hosted_root,
                place: OnceLock::new(),
                owners: OnceLock::new(),
                hosted: std::sync::Mutex::new(BTreeMap::new()),
            }),
        }
    }

    /// The stores of a host whose launch store is a directory: each mob the
    /// host creates keeps its blobs in the directory the launch keeps for
    /// that mob (`<state_dir>/hosted-mobs.d/<the mob's segment>/blobs`).
    ///
    /// Where that directory lies is the launch's to say, not this set's: a
    /// launch with a storage layout that is not ephemeral keeps it below
    /// its state directory, a launch with a WorkGraph store file below that
    /// file's directory, and the library's persistent composition below the
    /// directory it was composed over. A launch that is given this set and
    /// has none of the three keeps the blobs of a mob its host creates in
    /// memory, in a store that answers that it is not persistent.
    pub fn over_directory(launch: Arc<dyn BlobStore>) -> Self {
        Self::new(launch, HostedRoot::OfTheLaunch)
    }

    /// The stores of a host whose launch store is in memory: each mob the
    /// host creates keeps its blobs in a store in memory of its own.
    pub fn in_memory(launch: Arc<dyn BlobStore>) -> Self {
        Self::new(launch, HostedRoot::Memory)
    }

    /// The stores of a host whose launch store the embedder gave: a mob the
    /// host creates uses the store the embedder's answers for that mob, and
    /// where it answers none, the embedder's store itself.
    pub(crate) fn over_injected(launch: Arc<dyn BlobStore>) -> Self {
        Self::new(launch, HostedRoot::None)
    }

    /// The launch that owns these stores says where it keeps the
    /// directories of the mobs it creates beside its launch mob
    /// ([`crate::mob_handle_runtime::MobBootstrapSpec::hosted_mob_state`],
    /// the one answer every store of such a mob follows); `None` for a
    /// launch that keeps them nowhere. The first word stands.
    ///
    /// It is asked only by stores over a directory
    /// ([`Self::over_directory`]). Until it is said such stores give a mob
    /// the host created no store; a launch that keeps the directories
    /// nowhere keeps such a mob's blobs in this process's memory, as it
    /// keeps that mob's other stores.
    pub(crate) fn keep_where_the_launch_keeps_a_mobs_stores(&self, place: Option<HostedMobState>) {
        let _ = self.inner.place.set(place);
    }

    /// The launch that owns these stores names the record of its mobs. The
    /// first word stands. Until it is said no mob is given a store.
    pub(crate) fn follow(&self, owners: PrivateOwners) {
        let _ = self.inner.owners.set(owners);
    }

    /// The Core face: the launch's store, which answers a mob's own
    /// ([`BlobStore::store_of_mob`]). It is the store a composition gives
    /// its session service and its runtime machine.
    pub fn core(&self) -> Arc<dyn BlobStore> {
        Arc::new(HostBlobStore {
            stores: self.clone(),
        })
    }

    /// The raw-bytes store a door of the mob `mob_id` reads and writes: the
    /// one that mob's members' sessions use. `launch` is the launch's
    /// raw-bytes store, answered for a mob whose members use the launch's.
    /// A mob the host created, and a mob its member made, answer that
    /// mob's own, which reads through to the launch's for a blob it does
    /// not hold. A mob the record has not decided yet answers the launch's,
    /// as before a host kept a mob's blobs apart. `None` for stores no
    /// launch named its mobs to: such a door finds no blob and stores
    /// none.
    pub(crate) fn binary_of_mob(
        &self,
        mob_id: &str,
        launch: Option<&Arc<dyn BinaryBlobStore>>,
    ) -> Option<Arc<dyn BinaryBlobStore>> {
        match self.inner.owners.get()?.store_home_of(mob_id) {
            StoreHome::Launch | StoreHome::NotDecided => launch.cloned(),
            StoreHome::Hosted(hosted) => self.hosted_mob(&hosted).ok().map(|blobs| blobs.binary),
        }
    }

    /// The store the sessions of the members of the mob `mob_id` use, when
    /// it is not the launch's ([`BlobStore::store_of_mob`]).
    fn store_of_mob(&self, mob_id: &str) -> Result<Option<Arc<dyn BlobStore>>, BlobStoreError> {
        let Some(owners) = self.inner.owners.get() else {
            return Err(BlobStoreError::Unsupported(
                "the host's blob stores were asked for a mob's store before their launch named \
                 its mobs"
                    .to_string(),
            ));
        };
        match owners.store_home_of(mob_id) {
            StoreHome::Launch => Ok(None),
            StoreHome::Hosted(hosted) => Ok(Some(self.hosted_mob(&hosted)?.core)),
            // Whose the mob's members are is not decided yet (a creation
            // on the way to it is not read): their store asks again at
            // each read and write, and has the launch's until then.
            StoreHome::NotDecided => Ok(Some(Arc::new(UndecidedMobBlobStore {
                stores: self.clone(),
                mob_id: mob_id.to_string(),
            }))),
        }
    }

    /// The store the members of the mob `mob_id` use now: a host-created
    /// mob's own once the record says the mob is under one, and otherwise
    /// the launch's, which is also the answer while the record has not
    /// decided.
    fn store_now_of(&self, mob_id: &str) -> Result<Arc<dyn BlobStore>, BlobStoreError> {
        let Some(owners) = self.inner.owners.get() else {
            return Ok(Arc::clone(&self.inner.launch));
        };
        Ok(match owners.store_home_of(mob_id) {
            StoreHome::Launch | StoreHome::NotDecided => Arc::clone(&self.inner.launch),
            StoreHome::Hosted(hosted) => self.hosted_mob(&hosted)?.core,
        })
    }

    /// The store of the host-created mob `mob_id`, the same one for every
    /// asker while the mob stands.
    fn hosted_mob(&self, mob_id: &str) -> Result<HostedMobBlobs, BlobStoreError> {
        let mut hosted = self
            .inner
            .hosted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(blobs) = hosted.get(mob_id) {
            return Ok(blobs.clone());
        }
        // The mob's own raw-bytes store, read through to the launch's for a
        // blob it does not hold. The launch's raw bytes are read through
        // its Core face, the one these stores were made with.
        let of_the_hosts = |own: HostedMobBlobStore| {
            let own = Arc::new(own);
            let binary: Arc<dyn BinaryBlobStore> = Arc::new(ReadsThroughToTheLaunch {
                own: Arc::clone(&own),
                launch: Arc::new(BinaryBlobStoreAdapter::new(Arc::clone(&self.inner.launch))),
            });
            HostedMobBlobs {
                core: Arc::new(Base64BlobStoreAdapter::new(Arc::clone(&binary))),
                binary,
                own: Some(own),
            }
        };
        let blobs = match &self.inner.hosted_root {
            HostedRoot::OfTheLaunch => match self.inner.place.get() {
                None => {
                    return Err(BlobStoreError::Unsupported(
                        "the host's blob stores were asked for a mob's store before their \
                         launch said where it keeps a mob's stores"
                            .to_string(),
                    ));
                }
                Some(Some(place)) => {
                    let root = place
                        .path_of(&meerkat_mob::MobId::from(mob_id), &BLOBS)
                        .ok_or_else(|| {
                            BlobStoreError::Unsupported(
                                "a mob with an empty id has no blob store".to_string(),
                            )
                        })?;
                    of_the_hosts(HostedMobBlobStore::at(root))
                }
                Some(None) => of_the_hosts(HostedMobBlobStore::in_memory()),
            },
            HostedRoot::Memory => of_the_hosts(HostedMobBlobStore::in_memory()),
            HostedRoot::None => {
                // The embedder's store is asked for the mob's own. One
                // that answers none says it keeps every mob's blobs itself
                // ([`BlobStore::store_of_mob`]), as it did before a host
                // kept a mob's blobs apart, and this mob's stay with it.
                let core: Arc<dyn BlobStore> = match self.inner.launch.store_of_mob(mob_id)? {
                    Some(of_the_mob) => of_the_mob,
                    None => Arc::clone(&self.inner.launch),
                };
                HostedMobBlobs {
                    binary: Arc::new(BinaryBlobStoreAdapter::new(Arc::clone(&core))),
                    core,
                    own: None,
                }
            }
        };
        hosted.insert(mob_id.to_string(), blobs.clone());
        Ok(blobs)
    }

    /// The mob `mob_id` is gone, or a mob is about to be created under its
    /// id: the store the host made for it is closed and its handle is
    /// dropped. A closed store takes no write and finds no blob, whoever
    /// still holds it, and a later mob of the id is given a new one. A
    /// store in memory goes with its handle.
    ///
    /// It removes no file and opens nothing: the one release of the mob's
    /// directory ([`HostedMobState`]) does, and is called after this. A
    /// store the embedder's answers is the embedder's to keep or close.
    ///
    /// A mob that a member of the mob `mob_id` made keeps its blobs in this
    /// store too. The mob set's destroy ends such a mob before anything of
    /// the destroyed mob is released, so its images go with a mob that is
    /// gone; a made mob that was found and cannot be ended keeps the
    /// destroy incomplete, and nothing is released until it completes. A
    /// made mob the destroy did not end stands on with its images gone: one
    /// whose owner record or creation record could not be read at that
    /// moment, a quarantined mob, a mob its host kept past its owner's
    /// archive, and every made mob at a destroy the restore pass runs or of
    /// a mob set shared without its self-reference. A session of such a mob
    /// that stands at the destroy holds the closed store, and stores and
    /// reads no image from then on. A session of it built after the destroy
    /// is given a new, empty store under the id, and what it writes there
    /// is removed when a mob is created under the id.
    pub(crate) fn forget_mob(&self, mob_id: &str) {
        let forgotten = self
            .inner
            .hosted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(mob_id);
        if let Some(own) = forgotten.and_then(|blobs| blobs.own) {
            own.close();
        }
    }
}

/// The Core face of a host's stores: the launch's store for every read and
/// write, and the answer to which store a mob's members use.
struct HostBlobStore {
    stores: HostBlobStores,
}

#[async_trait]
impl BlobStore for HostBlobStore {
    async fn put_image(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
        self.stores.inner.launch.put_image(media_type, data).await
    }

    async fn put_artifact(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
        self.stores
            .inner
            .launch
            .put_artifact(media_type, data)
            .await
    }

    async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        self.stores.inner.launch.get(blob_id).await
    }

    async fn attest_address(
        &self,
        blob_id: &BlobId,
        payload: &BlobPayload,
    ) -> Result<BlobAddressAttestation, BlobStoreError> {
        self.stores
            .inner
            .launch
            .attest_address(blob_id, payload)
            .await
    }

    async fn get_with_encoded_limit(
        &self,
        blob_id: &BlobId,
        max_encoded_bytes: usize,
    ) -> Result<BlobPayload, BlobStoreError> {
        self.stores
            .inner
            .launch
            .get_with_encoded_limit(blob_id, max_encoded_bytes)
            .await
    }

    async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
        self.stores.inner.launch.delete(blob_id).await
    }

    async fn exists(&self, blob_id: &BlobId) -> Result<bool, BlobStoreError> {
        self.stores.inner.launch.exists(blob_id).await
    }

    fn is_persistent(&self) -> bool {
        self.stores.inner.launch.is_persistent()
    }

    fn max_blob_bytes(&self) -> Option<u64> {
        self.stores.inner.launch.max_blob_bytes()
    }

    fn store_of_mob(&self, mob_id: &str) -> Result<Option<Arc<dyn BlobStore>>, BlobStoreError> {
        self.stores.store_of_mob(mob_id)
    }
}

/// The raw-bytes store of one mob a host created: the mob's own store for
/// every write and every delete, and for a read the mob's own store first
/// and, where that holds no such blob, the launch's. What the mob wrote to
/// the launch's store before its host kept its blobs apart is read there;
/// nothing is copied and nothing of the launch's is removed. Once the
/// mob's own store is closed ([`HostBlobStores::forget_mob`]) nothing is
/// read through: the mob is gone, and a holder of its store finds no blob.
struct ReadsThroughToTheLaunch {
    own: Arc<HostedMobBlobStore>,
    launch: Arc<dyn BinaryBlobStore>,
}

#[async_trait]
impl BinaryBlobStore for ReadsThroughToTheLaunch {
    async fn put_bytes(&self, media_type: &str, data: Bytes) -> Result<BlobRef, BlobStoreError> {
        self.own.put_bytes(media_type, data).await
    }

    async fn put_bytes_addressed(
        &self,
        blob_id: BlobId,
        media_type: &str,
        data: Bytes,
    ) -> Result<BlobRef, BlobStoreError> {
        self.own
            .put_bytes_addressed(blob_id, media_type, data)
            .await
    }

    async fn get_bytes(&self, blob_id: &BlobId) -> Result<BinaryBlobPayload, BlobStoreError> {
        match self.own.get_bytes(blob_id).await {
            Err(BlobStoreError::NotFound(_)) if !self.own.is_closed() => {
                self.launch.get_bytes(blob_id).await
            }
            answered => answered,
        }
    }

    async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
        self.own.delete(blob_id).await
    }

    fn is_persistent(&self) -> bool {
        self.own.is_persistent()
    }

    /// The size the mob's own store states, and where it states none or
    /// holds no such blob, what the launch's states.
    async fn stored_size(&self, blob_id: &BlobId) -> Result<Option<u64>, BlobStoreError> {
        match self.own.stored_size(blob_id).await {
            Ok(None) | Err(BlobStoreError::NotFound(_)) if !self.own.is_closed() => {
                self.launch.stored_size(blob_id).await
            }
            answered => answered,
        }
    }
}

/// The store of the members of a mob the launch's record has not decided
/// yet: whose its members are is read from recorded creations, and the
/// record reads those in passes of its own, so a member can be built before
/// the creation that decides its mob is read.
///
/// Each read and write asks the record again. While it has not decided,
/// they go to the launch's store, as every mob's did before a host kept a
/// mob's blobs apart. Once it decides, they go to the store it names (the
/// launch's, or a host-created mob's own) and go there from then on: the
/// record's first word for a mob stands. What such a mob wrote to the
/// launch's store before the decision is read by it afterwards too, since
/// a host-created mob's read goes through to the launch's store.
struct UndecidedMobBlobStore {
    stores: HostBlobStores,
    mob_id: String,
}

impl UndecidedMobBlobStore {
    fn now(&self) -> Result<Arc<dyn BlobStore>, BlobStoreError> {
        self.stores.store_now_of(&self.mob_id)
    }
}

#[async_trait]
impl BlobStore for UndecidedMobBlobStore {
    async fn put_image(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
        self.now()?.put_image(media_type, data).await
    }

    async fn put_artifact(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
        self.now()?.put_artifact(media_type, data).await
    }

    async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        self.now()?.get(blob_id).await
    }

    async fn attest_address(
        &self,
        blob_id: &BlobId,
        payload: &BlobPayload,
    ) -> Result<BlobAddressAttestation, BlobStoreError> {
        self.now()?.attest_address(blob_id, payload).await
    }

    async fn get_with_encoded_limit(
        &self,
        blob_id: &BlobId,
        max_encoded_bytes: usize,
    ) -> Result<BlobPayload, BlobStoreError> {
        self.now()?
            .get_with_encoded_limit(blob_id, max_encoded_bytes)
            .await
    }

    async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
        self.now()?.delete(blob_id).await
    }

    async fn exists(&self, blob_id: &BlobId) -> Result<bool, BlobStoreError> {
        self.now()?.exists(blob_id).await
    }

    fn is_persistent(&self) -> bool {
        self.stores.inner.launch.is_persistent()
    }

    fn max_blob_bytes(&self) -> Option<u64> {
        self.stores.inner.launch.max_blob_bytes()
    }
}

/// Where one host-created mob's blobs are.
enum HostedMobBlobPlace {
    /// A directory of the mob's own, opened by the mob's first write or by
    /// the first read that finds it.
    Dir {
        root: PathBuf,
        opened: OnceLock<ObjectStoreBlobStore>,
    },
    /// This process's memory.
    Memory(ObjectStoreBlobStore),
}

/// The store of one host-created mob. Over a directory nothing is opened or
/// made until the mob's first write: a read of a mob that wrote nothing
/// finds no blob and leaves no directory behind. Once closed
/// ([`HostBlobStores::forget_mob`]) it takes no write and finds no blob.
struct HostedMobBlobStore {
    place: HostedMobBlobPlace,
    closed: AtomicBool,
}

impl HostedMobBlobStore {
    fn at(root: PathBuf) -> Self {
        Self {
            place: HostedMobBlobPlace::Dir {
                root,
                opened: OnceLock::new(),
            },
            closed: AtomicBool::new(false),
        }
    }

    fn in_memory() -> Self {
        Self {
            place: HostedMobBlobPlace::Memory(ObjectStoreBlobStore::memory()),
            closed: AtomicBool::new(false),
        }
    }

    /// The mob this store was made for is gone: no write is taken and no
    /// blob is found from now on.
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// The store, made if this is the mob's first write.
    fn for_a_write(&self) -> Result<&ObjectStoreBlobStore, BlobStoreError> {
        if self.is_closed() {
            return Err(BlobStoreError::Unsupported(
                "this blob store was a mob's own, and that mob is gone".to_string(),
            ));
        }
        match &self.place {
            HostedMobBlobPlace::Memory(store) => Ok(store),
            HostedMobBlobPlace::Dir { root, opened } => {
                if let Some(store) = opened.get() {
                    return Ok(store);
                }
                let store = ObjectStoreBlobStore::local(root.clone())?;
                Ok(opened.get_or_init(|| store))
            }
        }
    }

    /// The store, when something was written to it: by this handle, or to
    /// its directory by an earlier process.
    fn for_a_read(&self) -> Result<Option<&ObjectStoreBlobStore>, BlobStoreError> {
        if self.is_closed() {
            return Ok(None);
        }
        match &self.place {
            HostedMobBlobPlace::Memory(store) => Ok(Some(store)),
            HostedMobBlobPlace::Dir { root, opened } => {
                if let Some(store) = opened.get() {
                    return Ok(Some(store));
                }
                if !root.is_dir() {
                    return Ok(None);
                }
                let store = ObjectStoreBlobStore::local(root.clone())?;
                Ok(Some(opened.get_or_init(|| store)))
            }
        }
    }
}

#[async_trait]
impl BinaryBlobStore for HostedMobBlobStore {
    async fn put_bytes(&self, media_type: &str, data: Bytes) -> Result<BlobRef, BlobStoreError> {
        self.for_a_write()?.put_bytes(media_type, data).await
    }

    async fn put_bytes_addressed(
        &self,
        blob_id: BlobId,
        media_type: &str,
        data: Bytes,
    ) -> Result<BlobRef, BlobStoreError> {
        self.for_a_write()?
            .put_bytes_addressed(blob_id, media_type, data)
            .await
    }

    async fn get_bytes(&self, blob_id: &BlobId) -> Result<BinaryBlobPayload, BlobStoreError> {
        match self.for_a_read()? {
            Some(store) => store.get_bytes(blob_id).await,
            None => Err(BlobStoreError::NotFound(blob_id.clone())),
        }
    }

    async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
        match self.for_a_read()? {
            Some(store) => store.delete(blob_id).await,
            None => Ok(()),
        }
    }

    fn is_persistent(&self) -> bool {
        matches!(self.place, HostedMobBlobPlace::Dir { .. })
    }

    /// What the mob's store states: a mob that wrote nothing holds no blob
    /// and has no size to state, and nothing is opened for the question.
    async fn stored_size(&self, blob_id: &BlobId) -> Result<Option<u64>, BlobStoreError> {
        match self.for_a_read()? {
            Some(store) => store.stored_size(blob_id).await,
            None => Ok(None),
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use meerkat_core::blob::content_blob_id;

    /// A PNG of one pixel, base64: a payload both faces of a store accept.
    const PNG: &str = "iVBORw0KGgo=";

    /// A second payload of that kind, of other content.
    const OTHER_PNG: &str = "iVBORw0KGgoA";

    fn launch_store() -> (Arc<dyn BinaryBlobStore>, Arc<dyn BlobStore>) {
        let binary: Arc<dyn BinaryBlobStore> = Arc::new(ObjectStoreBlobStore::memory());
        let core: Arc<dyn BlobStore> = Arc::new(Base64BlobStoreAdapter::new(Arc::clone(&binary)));
        (binary, core)
    }

    /// The record of a launch whose own mob is `launch` and which composes
    /// the mob `second` beside it.
    fn owners_of_a_host() -> PrivateOwners {
        let owners = PrivateOwners::default();
        // A host's record follows its mob set: a mob it holds no
        // creation of is not decided, where a runtime of one mob would
        // take it for its own.
        owners.follow_a_mob_set_that_has_gone_in_tests();
        owners.bind_launch_mob("launch");
        owners.hosted_mobs().name("second");
        owners
    }

    fn stores_of_a_host(dir: &std::path::Path) -> (HostBlobStores, Arc<dyn BinaryBlobStore>) {
        let (launch_binary, launch) = launch_store();
        let stores = HostBlobStores::over_directory(launch);
        stores.keep_where_the_launch_keeps_a_mobs_stores(Some(HostedMobState::under(dir)));
        stores.follow(owners_of_a_host());
        (stores, launch_binary)
    }

    /// A member of a mob the host created writes that mob's own store: the
    /// launch's store holds nothing of it, so a reader of the launch's
    /// store that knows the blob's address finds no blob.
    #[tokio::test]
    async fn a_host_created_mobs_blob_is_not_in_the_launchs_store() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, launch_binary) = stores_of_a_host(dir.path());
        let core = stores.core();

        let of_second = core
            .store_of_mob("second")
            .expect("the mob the host created has a store")
            .expect("and it is not the launch's");
        let written = of_second.put_image("image/png", PNG).await.unwrap();
        assert_eq!(written.blob_id, content_blob_id("image/png", PNG));

        assert!(matches!(
            launch_binary.get_bytes(&written.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        assert!(matches!(
            core.get(&written.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        // The mob's door reads the store its members wrote.
        let door = stores
            .binary_of_mob("second", Some(&launch_binary))
            .expect("the mob's own raw-bytes store");
        assert_eq!(
            door.get_bytes(&written.blob_id).await.unwrap().media_type,
            "image/png"
        );
        assert!(
            dir.path()
                .join("hosted-mobs.d")
                .join("second")
                .join("blobs")
                .is_dir()
        );
    }

    /// The launch mob's members, the members of a mob a launch mob's member
    /// made and those of a mob no member and no host made keep the
    /// launch's store: the answer is "this store".
    #[tokio::test]
    async fn the_launch_mob_and_its_members_mobs_keep_the_launchs_store() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, _launch_binary) = stores_of_a_host(dir.path());
        let owners = stores.inner.owners.get().unwrap();
        owners.hold_the_creation_in_tests("made-by-launch", Some("launch"));
        owners.hold_the_creation_in_tests("made-by-no-member", None);
        let core = stores.core();

        for mob in ["launch", "made-by-launch", "made-by-no-member"] {
            assert!(core.store_of_mob(mob).unwrap().is_none(), "{mob}");
        }
    }

    /// A mob a member of a host-created mob made keeps its blobs in that
    /// host-created mob's store, and the launch's store holds nothing of
    /// them.
    #[tokio::test]
    async fn a_mob_made_under_a_host_created_mob_uses_that_mobs_store() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, launch_binary) = stores_of_a_host(dir.path());
        let owners = stores.inner.owners.get().unwrap();
        owners.hold_the_creation_in_tests("made-by-second", Some("second"));
        owners.hold_the_creation_in_tests("made-below-that", Some("made-by-second"));
        let core = stores.core();

        let of_second = core.store_of_mob("second").unwrap().unwrap();
        for mob in ["made-by-second", "made-below-that"] {
            let store = core.store_of_mob(mob).unwrap().unwrap();
            assert!(
                std::ptr::addr_eq(Arc::as_ptr(&store), Arc::as_ptr(&of_second)),
                "{mob}"
            );
        }
        let written = core
            .store_of_mob("made-below-that")
            .unwrap()
            .unwrap()
            .put_image("image/png", PNG)
            .await
            .unwrap();
        assert!(of_second.get(&written.blob_id).await.is_ok());
        assert!(matches!(
            launch_binary.get_bytes(&written.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
    }

    /// A blob the launch's store holds is read by a host-created mob's read
    /// that does not find it in the mob's own store: before the host kept a
    /// mob's blobs apart the mob wrote the launch's store, and what it
    /// wrote there is still read, at its sessions and at its door. Nothing
    /// is moved and nothing made by the read, a delete by the mob does not
    /// reach the launch's store, and the mob's own write goes to its own
    /// store, which the launch's readers do not read.
    #[tokio::test]
    async fn a_host_created_mob_reads_through_to_a_blob_the_launchs_store_holds() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, launch_binary) = stores_of_a_host(dir.path());
        let core = stores.core();
        // What an earlier release left: the mob's blob in the launch's store.
        let earlier = core.put_image("image/png", PNG).await.unwrap();

        let of_second = core.store_of_mob("second").unwrap().unwrap();
        let read = of_second
            .get(&earlier.blob_id)
            .await
            .expect("the mob's read reads through to the launch's store");
        assert_eq!(
            (read.media_type.as_str(), read.data.as_str()),
            ("image/png", PNG)
        );
        assert!(
            of_second
                .get_with_encoded_limit(&earlier.blob_id, PNG.len())
                .await
                .is_ok()
        );
        assert!(matches!(
            of_second.get_with_encoded_limit(&earlier.blob_id, 0).await,
            Err(BlobStoreError::ReadLimitExceeded { .. })
        ));
        let door = stores
            .binary_of_mob("second", Some(&launch_binary))
            .expect("the mob's own raw-bytes store");
        assert_eq!(
            door.get_bytes(&earlier.blob_id).await.unwrap().media_type,
            "image/png"
        );
        assert!(
            !dir.path().join("hosted-mobs.d").exists(),
            "a read through makes nothing and moves nothing"
        );

        // A delete by the mob does not reach the launch's store.
        of_second.delete(&earlier.blob_id).await.unwrap();
        assert!(core.get(&earlier.blob_id).await.is_ok());

        // The mob's own write goes to its own store. Equal content is one
        // blob in each store; other content is in the mob's alone.
        let again = of_second.put_image("image/png", PNG).await.unwrap();
        assert_eq!(again.blob_id, earlier.blob_id);
        let own = of_second.put_image("image/png", OTHER_PNG).await.unwrap();
        assert!(of_second.get(&own.blob_id).await.is_ok());
        assert!(matches!(
            launch_binary.get_bytes(&own.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        assert!(matches!(
            core.get(&own.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        assert!(
            dir.path()
                .join("hosted-mobs.d")
                .join("second")
                .join("blobs")
                .is_dir()
        );
    }

    /// A mob the record has not decided reads the launch's store, as every
    /// mob did before a host kept a mob's blobs apart.
    #[tokio::test]
    async fn an_undecided_mob_reads_the_launchs_store() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, _launch_binary) = stores_of_a_host(dir.path());
        let core = stores.core();
        let of_launch = core.put_image("image/png", PNG).await.unwrap();

        let undecided = core.store_of_mob("nobody-knows").unwrap().unwrap();
        assert!(undecided.get(&of_launch.blob_id).await.is_ok());
        assert!(undecided.exists(&of_launch.blob_id).await.unwrap());
    }

    /// A read of a mob that wrote nothing finds no blob and makes no
    /// directory, and a host with no host-created mob has none at all.
    #[tokio::test]
    async fn a_read_of_a_mob_that_wrote_nothing_makes_no_directory() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, launch_binary) = stores_of_a_host(dir.path());
        let door = stores
            .binary_of_mob("second", Some(&launch_binary))
            .unwrap();
        assert!(matches!(
            door.get_bytes(&content_blob_id("image/png", PNG)).await,
            Err(BlobStoreError::NotFound(_))
        ));
        door.delete(&content_blob_id("image/png", PNG))
            .await
            .unwrap();
        assert!(!dir.path().join("hosted-mobs.d").exists());
    }

    /// The same store is answered for a mob each time it is asked.
    #[tokio::test]
    async fn a_mobs_store_is_one_store_for_every_asker() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, _launch_binary) = stores_of_a_host(dir.path());
        let core = stores.core();
        let first = core.store_of_mob("second").unwrap().unwrap();
        let again = stores.core().store_of_mob("second").unwrap().unwrap();
        assert!(std::ptr::addr_eq(Arc::as_ptr(&first), Arc::as_ptr(&again)));
    }

    /// A forgotten mob's store is closed: it takes no write and finds no
    /// blob, whoever still holds it, and its files are left for the one
    /// release of the mob's directory. Once that release ran, a mob created
    /// again under the id reads none of the earlier mob's blobs, and its
    /// own first write makes the directory anew.
    #[tokio::test]
    async fn a_forgotten_mobs_store_is_closed_and_a_later_mob_of_its_id_reads_none_of_its_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, _launch_binary) = stores_of_a_host(dir.path());
        let core = stores.core();
        let of_the_earlier_mob = core.store_of_mob("second").unwrap().unwrap();
        let written = of_the_earlier_mob
            .put_image("image/png", PNG)
            .await
            .unwrap();
        let blobs = dir
            .path()
            .join("hosted-mobs.d")
            .join("second")
            .join("blobs");
        assert!(blobs.is_dir());
        // A blob of the launch's store, which the mob reads through to.
        let of_the_launch = core.put_image("image/png", OTHER_PNG).await.unwrap();
        assert!(of_the_earlier_mob.get(&of_the_launch.blob_id).await.is_ok());

        stores.forget_mob("second");
        // The store a session of the earlier mob may still hold.
        assert!(matches!(
            of_the_earlier_mob.put_image("image/png", PNG).await,
            Err(BlobStoreError::Unsupported(_))
        ));
        assert!(matches!(
            of_the_earlier_mob.get(&written.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        // A closed store reads nothing through to the launch's either.
        assert!(matches!(
            of_the_earlier_mob.get(&of_the_launch.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        // Forgetting removed no file: the release of the directory does.
        assert!(blobs.is_dir());
        HostedMobState::under(dir.path())
            .release_before_create(&meerkat_mob::MobId::from("second"))
            .unwrap();
        assert!(!blobs.exists());

        let of_the_later_mob = core.store_of_mob("second").unwrap().unwrap();
        assert!(!std::ptr::addr_eq(
            Arc::as_ptr(&of_the_earlier_mob),
            Arc::as_ptr(&of_the_later_mob)
        ));
        assert!(matches!(
            of_the_later_mob.get(&written.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        of_the_later_mob.put_image("image/png", PNG).await.unwrap();
        assert!(blobs.is_dir());
        // A mob that was never asked for has nothing to forget.
        stores.forget_mob("never-wrote");
    }

    /// A store in memory goes with its handle: a later mob of a forgotten
    /// mob's id reads none of its blobs.
    #[tokio::test]
    async fn a_forgotten_mobs_blobs_in_memory_are_not_read_by_a_later_mob_of_its_id() {
        let (_launch_binary, launch) = launch_store();
        let stores = HostBlobStores::in_memory(launch);
        stores.follow(owners_of_a_host());
        let core = stores.core();
        let written = core
            .store_of_mob("second")
            .unwrap()
            .unwrap()
            .put_image("image/png", PNG)
            .await
            .unwrap();

        stores.forget_mob("second");
        let of_the_later_mob = core.store_of_mob("second").unwrap().unwrap();
        assert!(matches!(
            of_the_later_mob.get(&written.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
    }

    /// Stores over a directory give a mob the host created no store until
    /// their launch said where it keeps such a mob's stores, and never the
    /// launch's. A launch that keeps them nowhere keeps the mob's blobs in
    /// memory, apart from the launch's.
    #[tokio::test]
    async fn stores_over_a_directory_wait_for_the_launch_to_say_where_a_mobs_stores_are() {
        let (launch_binary, launch) = launch_store();
        let stores = HostBlobStores::over_directory(launch);
        stores.follow(owners_of_a_host());
        assert!(matches!(
            stores.core().store_of_mob("second"),
            Err(BlobStoreError::Unsupported(_))
        ));
        assert!(
            stores
                .binary_of_mob("second", Some(&launch_binary))
                .is_none()
        );
        // The launch mob's members need no such place.
        assert!(stores.core().store_of_mob("launch").unwrap().is_none());

        stores.keep_where_the_launch_keeps_a_mobs_stores(None);
        let of_second = stores.core().store_of_mob("second").unwrap().unwrap();
        let written = of_second.put_image("image/png", PNG).await.unwrap();
        assert!(!of_second.is_persistent());
        assert!(matches!(
            launch_binary.get_bytes(&written.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
    }

    /// The members of a mob whose creation the record does not hold yet use
    /// the launch's store, as every mob did before a host kept a mob's
    /// blobs apart: nothing of theirs is refused. Once the record decides,
    /// the same store writes where the record says, and a mob that turns
    /// out to be under a host-created mob still reads what it wrote to the
    /// launch's store before the decision.
    #[tokio::test]
    async fn an_undecided_mobs_store_is_the_launchs_until_the_record_decides() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, launch_binary) = stores_of_a_host(dir.path());
        let owners = stores.inner.owners.get().unwrap();
        let core = stores.core();

        let of_second_later = core
            .store_of_mob("read-later-second")
            .expect("the mob's members are given a store")
            .expect("one that asks the record at each read and write");
        let before = of_second_later.put_image("image/png", PNG).await.unwrap();
        assert!(
            launch_binary.get_bytes(&before.blob_id).await.is_ok(),
            "while the record has not decided, the launch's store takes the blob, as before"
        );
        assert!(of_second_later.get(&before.blob_id).await.is_ok());
        assert!(!dir.path().join("hosted-mobs.d").exists());

        // The record reads the creation: the mob is a host-created mob's
        // member's. From here its writes go to that mob's own store.
        owners.hold_the_creation_in_tests("read-later-second", Some("second"));
        let after = of_second_later
            .put_image("image/png", OTHER_PNG)
            .await
            .unwrap();
        assert!(matches!(
            launch_binary.get_bytes(&after.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        let of_second = core.store_of_mob("second").unwrap().unwrap();
        assert!(of_second.get(&after.blob_id).await.is_ok());
        assert!(
            of_second_later.get(&before.blob_id).await.is_ok(),
            "what the mob wrote before the decision is read through to the launch's store"
        );

        // A mob the record then says is a launch mob's member's keeps the
        // launch's store.
        let of_launch_later = core.store_of_mob("read-later-launch").unwrap().unwrap();
        owners.hold_the_creation_in_tests("read-later-launch", Some("launch"));
        let kept = of_launch_later.put_image("image/png", PNG).await.unwrap();
        assert!(launch_binary.get_bytes(&kept.blob_id).await.is_ok());
        assert!(core.store_of_mob("read-later-launch").unwrap().is_none());
    }

    /// Stores no launch has named its mobs to give no mob a store. An
    /// embedder's launch store that answers no store of a mob's own keeps
    /// that mob's blobs itself, as it did before a host kept a mob's blobs
    /// apart: a mob the host created reads and writes the embedder's
    /// store, at its sessions and at its door.
    #[tokio::test]
    async fn stores_with_no_record_refuse_a_mob_and_an_embedders_store_keeps_it() {
        let (launch_binary, launch) = launch_store();
        let unnamed = HostBlobStores::in_memory(Arc::clone(&launch));
        assert!(matches!(
            unnamed.core().store_of_mob("second"),
            Err(BlobStoreError::Unsupported(_))
        ));

        let injected = HostBlobStores::over_injected(launch);
        injected.follow(owners_of_a_host());
        let of_second = injected
            .core()
            .store_of_mob("second")
            .expect("the mob's sessions are built")
            .expect("over the embedder's store");
        let written = of_second.put_image("image/png", PNG).await.unwrap();
        assert!(of_second.get(&written.blob_id).await.is_ok());
        assert!(
            launch_binary.get_bytes(&written.blob_id).await.is_ok(),
            "the embedder's store keeps the mob's blob itself"
        );
        let door = injected
            .binary_of_mob("second", Some(&launch_binary))
            .expect("the mob's door has a store to ask");
        assert_eq!(
            door.get_bytes(&written.blob_id).await.unwrap().media_type,
            "image/png"
        );
        assert!(injected.core().store_of_mob("launch").unwrap().is_none());
    }

    /// The door of a mob reads the store its members write: the launch's
    /// for the launch mob, a mob its member made and a mob the record has
    /// not decided, and a host-created mob's own for a mob that mob's
    /// member made.
    #[tokio::test]
    async fn a_mobs_door_reads_the_store_its_members_write() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, launch_binary) = stores_of_a_host(dir.path());
        let owners = stores.inner.owners.get().unwrap();
        owners.hold_the_creation_in_tests("made-by-launch", Some("launch"));
        owners.hold_the_creation_in_tests("made-by-second", Some("second"));

        for mob in ["launch", "made-by-launch", "nobody-knows"] {
            let door = stores
                .binary_of_mob(mob, Some(&launch_binary))
                .expect("the launch's store");
            assert!(std::ptr::addr_eq(
                Arc::as_ptr(&door),
                Arc::as_ptr(&launch_binary)
            ));
        }
        let of_second = stores
            .binary_of_mob("second", Some(&launch_binary))
            .expect("the host-created mob's own store");
        let below_second = stores
            .binary_of_mob("made-by-second", Some(&launch_binary))
            .expect("the store of the mob it was made under");
        assert!(std::ptr::addr_eq(
            Arc::as_ptr(&below_second),
            Arc::as_ptr(&of_second)
        ));
        assert!(!std::ptr::addr_eq(
            Arc::as_ptr(&of_second),
            Arc::as_ptr(&launch_binary)
        ));
    }
}
