//! The blob store a registered session's driver keeps its inputs' images in.
//!
//! The machine is made with one blob store and gives it to every session's
//! driver. A session whose member binding names a mob that store keeps
//! apart ([`meerkat_core::BlobStore::store_of_mob`]) has a store of its own:
//! its agent reads its inputs' images back from that store, so the driver
//! must write them there. The machine registers a session by its id alone
//! and so cannot tell; the owner that builds the session can, and binds the
//! store here, on the session's current registration, before the session's
//! actor exists.
//!
//! Nothing is recorded beside the driver: the store is a function of the
//! session's member binding, resolved by the owner each time it builds the
//! session. A replaced registration starts with the machine's store again
//! and is bound again by the build that follows it.

use std::sync::Arc;

use meerkat_core::types::SessionId;

use super::MeerkatMachine;

impl MeerkatMachine {
    /// Give the driver of `session_id`'s current registration the blob
    /// store of its session, and answer whether a registration was there to
    /// be given one. A session this machine has no registration for has no
    /// driver, and so nothing that stores an input's images: `false`.
    ///
    /// The caller resolves `blob_store` from the session's own member
    /// binding ([`meerkat_core::blob_store_of_member`]) over the store this
    /// machine was made with. An input the driver admits before this call
    /// keeps its images in the machine's own store.
    pub async fn bind_session_blob_store(
        &self,
        session_id: &SessionId,
        blob_store: Arc<dyn meerkat_core::BlobStore>,
    ) -> bool {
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
}
