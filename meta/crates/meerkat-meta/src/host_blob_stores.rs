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
//! mob's own. The members of a mob the record has not decided are given a
//! store that waits for the decision ([`UndecidedMobBlobStore`]): their
//! sessions are built, and until the record decides an image they would
//! store is refused, never written to a store that may be another mob's.
//!
//! A mob's store has no lifecycle of its own. It is found by the mob's id
//! (`<state_dir>/hosted-mobs.d/<the mob's segment>/blobs`), is made by the
//! mob's first write, is read as empty while nothing was written, and is
//! removed with the mob ([`HostBlobStores::release_mob`]).

use std::collections::BTreeMap;
use std::path::PathBuf;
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
use crate::private_owners::{PrivateOwners, StoreHome};

/// The name, below a hosted mob's own directory, of its blob store.
const HOSTED_MOB_BLOBS_DIR: &str = "blobs";

/// Where the stores of the mobs a host created are kept.
enum HostedRoot {
    /// One directory per mob below this one
    /// (`<this>/<the mob's segment>/blobs`): the launch's store is a
    /// directory of the host too.
    Dir(PathBuf),
    /// In this process's memory: the launch's store is in memory.
    Memory,
    /// Nowhere of the host's: the launch's store was given by the
    /// embedder, and a place beside it cannot be derived. A mob the host
    /// created uses the store the embedder's answers for it
    /// ([`BlobStore::store_of_mob`]), and where it answers none, a store
    /// that refuses every write and finds no blob: never the launch's.
    None,
}

/// The two faces of one mob's own store.
#[derive(Clone)]
struct HostedMobBlobs {
    binary: Arc<dyn BinaryBlobStore>,
    core: Arc<dyn BlobStore>,
}

struct Inner {
    /// The launch's store.
    launch: Arc<dyn BlobStore>,
    hosted_root: HostedRoot,
    /// The launch's record of its mobs, once the launch that owns these
    /// stores named it ([`HostBlobStores::follow`]).
    owners: OnceLock<PrivateOwners>,
    /// The stores of the mobs the host created that were asked for, by mob
    /// id: handles, not facts. A mob's entry is dropped when the mob is
    /// released, and a later mob of the id gets a new one.
    hosted: std::sync::Mutex<BTreeMap<String, HostedMobBlobs>>,
}

/// The blob stores of one host: see the module.
#[derive(Clone)]
pub(crate) struct HostBlobStores {
    inner: Arc<Inner>,
}

impl HostBlobStores {
    fn new(launch: Arc<dyn BlobStore>, hosted_root: HostedRoot) -> Self {
        Self {
            inner: Arc::new(Inner {
                launch,
                hosted_root,
                owners: OnceLock::new(),
                hosted: std::sync::Mutex::new(BTreeMap::new()),
            }),
        }
    }

    /// The stores of a host whose launch store is a directory: each mob the
    /// host creates keeps its blobs below `hosted_mobs_dir`, in a directory
    /// of its own.
    pub(crate) fn over_directory(launch: Arc<dyn BlobStore>, hosted_mobs_dir: PathBuf) -> Self {
        Self::new(launch, HostedRoot::Dir(hosted_mobs_dir))
    }

    /// The stores of a host whose launch store is in memory.
    pub(crate) fn in_memory(launch: Arc<dyn BlobStore>) -> Self {
        Self::new(launch, HostedRoot::Memory)
    }

    /// The stores of a host whose launch store the embedder gave: a mob the
    /// host creates uses the store the embedder's answers for that mob, and
    /// where it answers none is refused its writes and its reads.
    pub(crate) fn over_injected(launch: Arc<dyn BlobStore>) -> Self {
        Self::new(launch, HostedRoot::None)
    }

    /// The launch that owns these stores names the record of its mobs. The
    /// first word stands. Until it is said no mob is given a store.
    pub(crate) fn follow(&self, owners: PrivateOwners) {
        let _ = self.inner.owners.set(owners);
    }

    /// The Core face: the launch's store, which answers a mob's own.
    pub(crate) fn core(&self) -> Arc<dyn BlobStore> {
        Arc::new(HostBlobStore {
            stores: self.clone(),
        })
    }

    /// The store the launch's runtime machine is made with: what the
    /// driver of a session has until the session's owner gives it the
    /// session's own store
    /// ([`meerkat_runtime::MeerkatMachine::bind_session_blob_store`]).
    ///
    /// A driver keeps the images of each input it admits, and the
    /// machine cannot tell whose a session is. The session service
    /// gives every session it builds its store before the session's
    /// actor exists, so only an input admitted for a session this
    /// process has not built meets this store. It takes nothing: such
    /// an input is refused when it carries an image, and admitted as
    /// ever when it carries none, so a session that may be a member of
    /// a mob with a store of its own never writes the launch's.
    pub(crate) fn for_unbound_drivers() -> Arc<dyn BlobStore> {
        Arc::new(UnboundDriverBlobStore)
    }

    /// The raw-bytes store a door of the mob `mob_id` reads and writes: the
    /// one that mob's members' sessions use. `launch` is the launch's
    /// raw-bytes store, answered for a mob whose members use the launch's.
    /// A mob the host created, and a mob its member made, answer that
    /// mob's own. `None` for a mob whose members have no store yet or at
    /// all (one the record has not decided, an embedder's launch store,
    /// stores no launch named its mobs to): its door finds no blob and
    /// stores none, and never reaches the launch's store.
    pub(crate) fn binary_of_mob(
        &self,
        mob_id: &str,
        launch: Option<&Arc<dyn BinaryBlobStore>>,
    ) -> Option<Arc<dyn BinaryBlobStore>> {
        match self.inner.owners.get()?.store_home_of(mob_id) {
            StoreHome::Launch => launch.cloned(),
            StoreHome::Hosted(hosted) => self.hosted_mob(&hosted).ok().map(|blobs| blobs.binary),
            StoreHome::NotDecided => None,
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
            // on the way to it is not read): their store waits for it.
            StoreHome::NotDecided => Ok(Some(Arc::new(UndecidedMobBlobStore {
                stores: self.clone(),
                mob_id: mob_id.to_string(),
            }))),
        }
    }

    /// The store the members of the mob `mob_id` use, once the record
    /// decides whose they are: the launch's, or a host-created mob's own.
    /// `None` while it does not.
    fn decided_store_of(&self, mob_id: &str) -> Result<Option<Arc<dyn BlobStore>>, BlobStoreError> {
        let Some(owners) = self.inner.owners.get() else {
            return Ok(None);
        };
        Ok(match owners.store_home_of(mob_id) {
            StoreHome::Launch => Some(Arc::clone(&self.inner.launch)),
            StoreHome::Hosted(hosted) => Some(self.hosted_mob(&hosted)?.core),
            StoreHome::NotDecided => None,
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
        let of_raw_bytes = |binary: Arc<dyn BinaryBlobStore>| HostedMobBlobs {
            core: Arc::new(Base64BlobStoreAdapter::new(Arc::clone(&binary))),
            binary,
        };
        let blobs = match &self.inner.hosted_root {
            HostedRoot::Dir(dir) => of_raw_bytes(Arc::new(HostedMobBlobStore::at(
                hosted_mob_blob_dir(dir, mob_id)?,
            ))),
            HostedRoot::Memory => of_raw_bytes(Arc::new(ObjectStoreBlobStore::memory())),
            HostedRoot::None => {
                // The embedder's store is asked for the mob's own. One
                // that answers none keeps every mob's blobs itself, and
                // this mob's are then kept nowhere.
                let core: Arc<dyn BlobStore> = match self.inner.launch.store_of_mob(mob_id)? {
                    Some(of_the_mob) => of_the_mob,
                    None => Arc::new(NoStoreOfTheMob),
                };
                HostedMobBlobs {
                    binary: Arc::new(BinaryBlobStoreAdapter::new(Arc::clone(&core))),
                    core,
                }
            }
        };
        hosted.insert(mob_id.to_string(), blobs.clone());
        Ok(blobs)
    }

    /// The mob `mob_id` is gone, or a mob is about to be created under its
    /// id: its store goes, with every blob in it, so that a later mob of
    /// the id reads none of them. Opens nothing; a mob that wrote no blob
    /// has nothing to remove.
    ///
    /// # Errors
    /// The directory is there and cannot be removed.
    pub(crate) fn release_mob(&self, mob_id: &str) -> std::io::Result<()> {
        self.inner
            .hosted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(mob_id);
        let HostedRoot::Dir(dir) = &self.inner.hosted_root else {
            return Ok(());
        };
        let Ok(blobs) = hosted_mob_blob_dir(dir, mob_id) else {
            return Ok(());
        };
        match std::fs::remove_dir_all(&blobs) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// `<dir>/<the mob's segment>/blobs`: the blob store of the host-created
/// mob `mob_id`. The segment is the stored name a hosted mob's directory
/// has everywhere ([`crate::memory::sqlite_store::hosted_mob_segment`]).
fn hosted_mob_blob_dir(dir: &std::path::Path, mob_id: &str) -> Result<PathBuf, BlobStoreError> {
    let segment = crate::memory::sqlite_store::hosted_mob_segment(mob_id).ok_or_else(|| {
        BlobStoreError::Unsupported("a mob with an empty id has no blob store".to_string())
    })?;
    Ok(dir.join(segment).join(HOSTED_MOB_BLOBS_DIR))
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

/// The store of a host-created mob on a launch whose blob store the
/// embedder gave, where that store keeps no store of the mob's own: it
/// refuses every write and finds no blob, so the mob's members' sessions
/// are built and nothing of theirs is kept in the launch's store.
struct NoStoreOfTheMob;

#[async_trait]
impl BlobStore for NoStoreOfTheMob {
    async fn put_image(&self, _media_type: &str, _data: &str) -> Result<BlobRef, BlobStoreError> {
        Err(BlobStoreError::Unsupported(
            "the host's blob store was given by its embedder, which keeps no store for a mob \
             the host created"
                .to_string(),
        ))
    }

    async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        Err(BlobStoreError::NotFound(blob_id.clone()))
    }

    async fn delete(&self, _blob_id: &BlobId) -> Result<(), BlobStoreError> {
        Ok(())
    }

    fn is_persistent(&self) -> bool {
        false
    }
}

/// The store of a session's driver before the session's owner gave it one
/// ([`HostBlobStores::for_unbound_drivers`]): it takes nothing and holds
/// nothing.
struct UnboundDriverBlobStore;

#[async_trait]
impl BlobStore for UnboundDriverBlobStore {
    async fn put_image(&self, _media_type: &str, _data: &str) -> Result<BlobRef, BlobStoreError> {
        Err(BlobStoreError::Unsupported(
            "this session has no blob store yet: the host keeps a mob's blobs apart, and \
             the session has not been built in this process"
                .to_string(),
        ))
    }

    async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        Err(BlobStoreError::NotFound(blob_id.clone()))
    }

    async fn delete(&self, _blob_id: &BlobId) -> Result<(), BlobStoreError> {
        Ok(())
    }

    fn is_persistent(&self) -> bool {
        false
    }
}

/// The store of the members of a mob the launch's record has not decided
/// yet: whose its members are is read from recorded creations, and the
/// record reads those in passes of its own, so a member can be built before
/// the creation that decides its mob is read.
///
/// Each read and write asks the record again. Once it decides, they go to
/// the store it names (the launch's, or a host-created mob's own), and they
/// go there from then on: the record's first word for a mob stands. Until
/// then a write is refused and a reference is not found, so nothing of the
/// mob's members is written to a store that may be another mob's. A session
/// over this store is built and runs either way.
struct UndecidedMobBlobStore {
    stores: HostBlobStores,
    mob_id: String,
}

impl UndecidedMobBlobStore {
    fn decided(&self) -> Result<Option<Arc<dyn BlobStore>>, BlobStoreError> {
        self.stores.decided_store_of(&self.mob_id)
    }

    fn not_decided() -> BlobStoreError {
        BlobStoreError::Unsupported(
            "this mob's members have no blob store yet: the host keeps a mob's blobs apart, \
             and whose this mob's are is not decided"
                .to_string(),
        )
    }
}

#[async_trait]
impl BlobStore for UndecidedMobBlobStore {
    async fn put_image(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
        match self.decided()? {
            Some(store) => store.put_image(media_type, data).await,
            None => Err(Self::not_decided()),
        }
    }

    async fn put_artifact(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
        match self.decided()? {
            Some(store) => store.put_artifact(media_type, data).await,
            None => Err(Self::not_decided()),
        }
    }

    async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        match self.decided()? {
            Some(store) => store.get(blob_id).await,
            None => Err(BlobStoreError::NotFound(blob_id.clone())),
        }
    }

    async fn attest_address(
        &self,
        blob_id: &BlobId,
        payload: &BlobPayload,
    ) -> Result<BlobAddressAttestation, BlobStoreError> {
        match self.decided()? {
            Some(store) => store.attest_address(blob_id, payload).await,
            None => Ok(BlobAddressAttestation::Unattested),
        }
    }

    async fn get_with_encoded_limit(
        &self,
        blob_id: &BlobId,
        max_encoded_bytes: usize,
    ) -> Result<BlobPayload, BlobStoreError> {
        match self.decided()? {
            Some(store) => {
                store
                    .get_with_encoded_limit(blob_id, max_encoded_bytes)
                    .await
            }
            None => Err(BlobStoreError::NotFound(blob_id.clone())),
        }
    }

    async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
        match self.decided()? {
            Some(store) => store.delete(blob_id).await,
            None => Ok(()),
        }
    }

    async fn exists(&self, blob_id: &BlobId) -> Result<bool, BlobStoreError> {
        match self.decided()? {
            Some(store) => store.exists(blob_id).await,
            None => Ok(false),
        }
    }

    fn is_persistent(&self) -> bool {
        self.stores.inner.launch.is_persistent()
    }

    fn max_blob_bytes(&self) -> Option<u64> {
        self.stores.inner.launch.max_blob_bytes()
    }
}

/// The store of one host-created mob, over a directory of its own. Nothing
/// is opened or made until the mob's first write: a read of a mob that
/// wrote nothing finds no blob and leaves no directory behind.
struct HostedMobBlobStore {
    root: PathBuf,
    opened: OnceLock<ObjectStoreBlobStore>,
}

impl HostedMobBlobStore {
    fn at(root: PathBuf) -> Self {
        Self {
            root,
            opened: OnceLock::new(),
        }
    }

    /// The store, made if this is the mob's first write.
    fn for_a_write(&self) -> Result<&ObjectStoreBlobStore, BlobStoreError> {
        if let Some(store) = self.opened.get() {
            return Ok(store);
        }
        let store = ObjectStoreBlobStore::local(self.root.clone())?;
        Ok(self.opened.get_or_init(|| store))
    }

    /// The store, when something was written to it: by this handle, or to
    /// its directory by an earlier process.
    fn for_a_read(&self) -> Result<Option<&ObjectStoreBlobStore>, BlobStoreError> {
        if let Some(store) = self.opened.get() {
            return Ok(Some(store));
        }
        if !self.root.is_dir() {
            return Ok(None);
        }
        let store = ObjectStoreBlobStore::local(self.root.clone())?;
        Ok(Some(self.opened.get_or_init(|| store)))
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
        true
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use meerkat_core::blob::content_blob_id;

    /// A PNG of one pixel, base64: a payload both faces of a store accept.
    const PNG: &str = "iVBORw0KGgo=";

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
        let stores = HostBlobStores::over_directory(launch, dir.join("hosted-mobs.d"));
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

    /// A blob of the launch mob is not found in a host-created mob's store,
    /// and equal content written by both is one blob in each.
    #[tokio::test]
    async fn a_launch_blob_is_not_in_a_host_created_mobs_store() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, _launch_binary) = stores_of_a_host(dir.path());
        let core = stores.core();
        let of_launch = core.put_image("image/png", PNG).await.unwrap();

        let of_second = core.store_of_mob("second").unwrap().unwrap();
        assert!(matches!(
            of_second.get(&of_launch.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        let again = of_second.put_image("image/png", PNG).await.unwrap();
        assert_eq!(again.blob_id, of_launch.blob_id);
        assert!(of_second.get(&again.blob_id).await.is_ok());
        assert!(core.get(&of_launch.blob_id).await.is_ok());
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

    /// A released mob's store is gone with its blobs: a mob created again
    /// under the id reads none of them.
    #[tokio::test]
    async fn a_released_mobs_blobs_are_not_read_by_a_later_mob_of_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, _launch_binary) = stores_of_a_host(dir.path());
        let core = stores.core();
        let written = core
            .store_of_mob("second")
            .unwrap()
            .unwrap()
            .put_image("image/png", PNG)
            .await
            .unwrap();

        stores.release_mob("second").unwrap();
        assert!(
            !dir.path()
                .join("hosted-mobs.d")
                .join("second")
                .join("blobs")
                .exists()
        );
        let of_the_later_mob = core.store_of_mob("second").unwrap().unwrap();
        assert!(matches!(
            of_the_later_mob.get(&written.blob_id).await,
            Err(BlobStoreError::NotFound(_))
        ));
        // A release of a mob that wrote nothing removes nothing and fails
        // at nothing.
        stores.release_mob("never-wrote").unwrap();
    }

    /// The members of a mob whose creation the record does not hold are
    /// given a store that waits: while the record does not decide whose
    /// they are it takes nothing and holds nothing, so nothing of theirs
    /// reaches the launch's store or another mob's; once the record
    /// decides, the same store writes where the record says.
    #[tokio::test]
    async fn an_undecided_mobs_store_waits_for_the_record_to_decide() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, launch_binary) = stores_of_a_host(dir.path());
        let owners = stores.inner.owners.get().unwrap();
        let core = stores.core();
        let address = content_blob_id("image/png", PNG);

        let of_launch_later = core
            .store_of_mob("read-later-launch")
            .expect("the mob's members are given a store")
            .expect("which is not the launch's while it is not decided");
        let of_second_later = core.store_of_mob("read-later-second").unwrap().unwrap();
        for store in [&of_launch_later, &of_second_later] {
            assert!(matches!(
                store.put_image("image/png", PNG).await,
                Err(BlobStoreError::Unsupported(_))
            ));
            assert!(matches!(
                store.get(&address).await,
                Err(BlobStoreError::NotFound(_))
            ));
        }
        assert!(matches!(
            launch_binary.get_bytes(&address).await,
            Err(BlobStoreError::NotFound(_))
        ));
        assert!(!dir.path().join("hosted-mobs.d").exists());

        // The record reads the creations: one mob is a launch mob's
        // member's, the other a host-created mob's member's.
        owners.hold_the_creation_in_tests("read-later-second", Some("second"));
        of_second_later.put_image("image/png", PNG).await.unwrap();
        assert!(matches!(
            launch_binary.get_bytes(&address).await,
            Err(BlobStoreError::NotFound(_))
        ));
        let of_second = core.store_of_mob("second").unwrap().unwrap();
        assert!(of_second.get(&address).await.is_ok());

        owners.hold_the_creation_in_tests("read-later-launch", Some("launch"));
        of_launch_later.put_image("image/png", PNG).await.unwrap();
        assert!(launch_binary.get_bytes(&address).await.is_ok());
    }

    /// Stores no launch has named its mobs to give no mob a store. An
    /// embedder's launch store that keeps no store of a mob's own gives a
    /// mob the host created one that refuses its writes and finds none of
    /// its reads, at its sessions and at its door, and the embedder's
    /// store takes nothing of it.
    #[tokio::test]
    async fn stores_with_no_record_and_an_embedders_store_refuse_a_mob() {
        let (launch_binary, launch) = launch_store();
        let unnamed = HostBlobStores::in_memory(Arc::clone(&launch));
        assert!(matches!(
            unnamed.core().store_of_mob("second"),
            Err(BlobStoreError::Unsupported(_))
        ));

        let injected = HostBlobStores::over_injected(launch);
        injected.follow(owners_of_a_host());
        let address = content_blob_id("image/png", PNG);
        let of_second = injected
            .core()
            .store_of_mob("second")
            .expect("the mob's sessions are built")
            .expect("over a store that is not the launch's");
        assert!(matches!(
            of_second.put_image("image/png", PNG).await,
            Err(BlobStoreError::Unsupported(_))
        ));
        assert!(matches!(
            of_second.get(&address).await,
            Err(BlobStoreError::NotFound(_))
        ));
        let door = injected
            .binary_of_mob("second", Some(&launch_binary))
            .expect("the mob's door has a store to ask");
        assert!(
            door.put_bytes("image/png", Bytes::from_static(b"bytes"))
                .await
                .is_err()
        );
        assert!(matches!(
            door.get_bytes(&address).await,
            Err(BlobStoreError::NotFound(_))
        ));
        assert!(matches!(
            launch_binary.get_bytes(&address).await,
            Err(BlobStoreError::NotFound(_))
        ));
        assert!(injected.core().store_of_mob("launch").unwrap().is_none());
    }

    /// The store the launch's runtime machine is made with takes nothing
    /// and holds nothing, and the launch's store is not written through
    /// it.
    #[tokio::test]
    async fn the_store_of_an_unbound_driver_takes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (_stores, launch_binary) = stores_of_a_host(dir.path());
        let unbound = HostBlobStores::for_unbound_drivers();
        let address = content_blob_id("image/png", PNG);

        assert!(matches!(
            unbound.put_image("image/png", PNG).await,
            Err(BlobStoreError::Unsupported(_))
        ));
        assert!(matches!(
            unbound.put_artifact("text/plain", PNG).await,
            Err(BlobStoreError::Unsupported(_))
        ));
        assert!(matches!(
            unbound.get(&address).await,
            Err(BlobStoreError::NotFound(_))
        ));
        assert!(matches!(
            launch_binary.get_bytes(&address).await,
            Err(BlobStoreError::NotFound(_))
        ));
    }

    /// The door of a mob reads the store its members write: the launch's
    /// for the launch mob and a mob its member made, a host-created mob's
    /// own for a mob that mob's member made, none for a mob whose members
    /// have none yet.
    #[tokio::test]
    async fn a_mobs_door_reads_the_store_its_members_write() {
        let dir = tempfile::tempdir().unwrap();
        let (stores, launch_binary) = stores_of_a_host(dir.path());
        let owners = stores.inner.owners.get().unwrap();
        owners.hold_the_creation_in_tests("made-by-launch", Some("launch"));
        owners.hold_the_creation_in_tests("made-by-second", Some("second"));

        for mob in ["launch", "made-by-launch"] {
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
        assert!(
            stores
                .binary_of_mob("nobody-knows", Some(&launch_binary))
                .is_none()
        );
    }
}
