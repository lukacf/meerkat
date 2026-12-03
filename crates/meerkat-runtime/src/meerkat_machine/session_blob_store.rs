//! The blob store a registered session's driver keeps its inputs' images in.
//!
//! The machine is made with one blob store and gives it to every session's
//! driver. A session whose member binding names a mob that store keeps
//! apart ([`meerkat_core::BlobStore::store_of_mob`]) has a store of its own:
//! its agent reads its inputs' images back from that store, so the driver
//! must write them there. The machine registers a session by its id alone
//! and so cannot tell; the owner that builds the session can, and gives the
//! store here before the session's actor exists.
//!
//! The machine keeps what the owner gave by the session's runtime id, so a
//! later registration of the session makes its driver with the same store.
//! It is a handle, not a fact: the store is a function of the session's
//! member binding, and the owner resolves it again each time it builds the
//! session. A session no owner gave a store keeps the machine's own: a host
//! that must not let such a session write its own store makes the machine
//! with a store that refuses.

use std::sync::{Arc, Weak};

use async_trait::async_trait;
use meerkat_core::types::SessionId;
use meerkat_core::{
    BlobAddressAttestation, BlobId, BlobPayload, BlobRef, BlobStore, BlobStoreError,
};

use super::MeerkatMachine;

impl MeerkatMachine {
    /// Give the session `session_id` its blob store: the driver of its
    /// current registration, and of every later one, keeps the images of
    /// the inputs it admits there. Answers whether a registration was there
    /// to be given it now; the store is kept for a later one either way.
    ///
    /// The caller resolves `blob_store` from the session's own member
    /// binding ([`meerkat_core::blob_store_of_member`]). An input a driver
    /// of the session admitted before this call keeps its images in the
    /// store that driver had then.
    pub async fn bind_session_blob_store(
        &self,
        session_id: &SessionId,
        blob_store: Arc<dyn meerkat_core::BlobStore>,
    ) -> bool {
        // Kept first: a registration made from here on makes its driver
        // with it, and the registration that stands now is given it below.
        self.session_blob_stores
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                Self::logical_runtime_id(session_id),
                Arc::clone(&blob_store),
            );
        let driver = {
            let sessions = self.sessions.read().await;
            sessions
                .get(session_id)
                .map(|entry| Arc::clone(&entry.driver))
        };
        match driver {
            Some(driver) => {
                driver.lock().await.bind_blob_store(blob_store);
                true
            }
            None => false,
        }
    }

    /// The blob store the peer attachments of the session `session_id` are
    /// read from: the store its owner gave it
    /// ([`Self::bind_session_blob_store`]), and the machine's own for a
    /// session no owner gave one. What a message to the session attaches
    /// is shown by what this store holds, so a session of a mob whose
    /// blobs its host keeps apart is shown that mob's blobs and no other
    /// mob's. `None` for a session no owner gave a store on a machine that
    /// has none.
    pub fn peer_attachment_blob_store_of(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn BlobStore>> {
        let bound = self
            .session_blob_stores
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&Self::logical_runtime_id(session_id))
            .cloned();
        bound.or_else(|| self.blob_store.clone())
    }

    /// The store the sends of the session `session_id` read what they
    /// attach from, for a holder that is made before the session's owner
    /// gave the session its store (a member placed on this machine gets
    /// its comms runtime before its session is built). It asks
    /// [`Self::peer_attachment_blob_store_of`] at each read, so it reads
    /// the session's own store from the moment the owner gives it, and the
    /// machine's own until then. It keeps no hold on the machine: once the
    /// machine is gone it finds no blob and takes none.
    pub fn peer_attachment_blob_store_for_sends(
        self: &Arc<Self>,
        session_id: &SessionId,
    ) -> Arc<dyn BlobStore> {
        Arc::new(SessionAttachmentBlobStore {
            machine: Arc::downgrade(self),
            session_id: session_id.clone(),
        })
    }
}

/// [`MeerkatMachine::peer_attachment_blob_store_for_sends`]: the store of
/// one session's attachments, asked of the machine at each read.
struct SessionAttachmentBlobStore {
    machine: Weak<MeerkatMachine>,
    session_id: SessionId,
}

impl SessionAttachmentBlobStore {
    /// The session's store now, when the machine stands and has one for it.
    fn now(&self) -> Option<Arc<dyn BlobStore>> {
        self.machine
            .upgrade()?
            .peer_attachment_blob_store_of(&self.session_id)
    }

    fn no_store() -> BlobStoreError {
        BlobStoreError::Unsupported("this session has no blob store on this host".to_string())
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl BlobStore for SessionAttachmentBlobStore {
    async fn put_image(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
        match self.now() {
            Some(store) => store.put_image(media_type, data).await,
            None => Err(Self::no_store()),
        }
    }

    async fn put_artifact(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
        match self.now() {
            Some(store) => store.put_artifact(media_type, data).await,
            None => Err(Self::no_store()),
        }
    }

    async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        match self.now() {
            Some(store) => store.get(blob_id).await,
            None => Err(BlobStoreError::NotFound(blob_id.clone())),
        }
    }

    async fn attest_address(
        &self,
        blob_id: &BlobId,
        payload: &BlobPayload,
    ) -> Result<BlobAddressAttestation, BlobStoreError> {
        match self.now() {
            Some(store) => store.attest_address(blob_id, payload).await,
            None => Ok(BlobAddressAttestation::Unattested),
        }
    }

    async fn get_with_encoded_limit(
        &self,
        blob_id: &BlobId,
        max_encoded_bytes: usize,
    ) -> Result<BlobPayload, BlobStoreError> {
        match self.now() {
            Some(store) => {
                store
                    .get_with_encoded_limit(blob_id, max_encoded_bytes)
                    .await
            }
            None => Err(BlobStoreError::NotFound(blob_id.clone())),
        }
    }

    async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
        match self.now() {
            Some(store) => store.delete(blob_id).await,
            None => Ok(()),
        }
    }

    async fn exists(&self, blob_id: &BlobId) -> Result<bool, BlobStoreError> {
        match self.now() {
            Some(store) => store.exists(blob_id).await,
            None => Ok(false),
        }
    }

    fn is_persistent(&self) -> bool {
        self.now().is_some_and(|store| store.is_persistent())
    }

    fn max_blob_bytes(&self) -> Option<u64> {
        self.now().and_then(|store| store.max_blob_bytes())
    }

    fn store_of_mob(&self, mob_id: &str) -> Result<Option<Arc<dyn BlobStore>>, BlobStoreError> {
        match self.now() {
            Some(store) => store.store_of_mob(mob_id),
            None => Ok(None),
        }
    }
}
