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

use std::sync::Arc;

use meerkat_core::types::SessionId;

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
}
