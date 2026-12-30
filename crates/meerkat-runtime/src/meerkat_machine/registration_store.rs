//! The store handle one registration writes through.
//!
//! A registration built from the store writes through the handle the store
//! answered when the runtime's writer generation was opened
//! ([`RuntimeStore::open_runtime_generation`]). A store that keeps writer
//! generations stamps that handle and refuses whatever is still written
//! through it once the runtime's generation advanced. A registration built
//! on the machine's own handle would carry no generation, and nothing it
//! wrote would ever be refused for it.
//!
//! [`RegistrationStore`] is that handle as a type. On a machine with a store
//! only [`RegistrationStore::open`] makes one, and it asks the store first;
//! [`RegistrationStore::storeless`] makes the handle of a registration
//! without a store and refuses on a machine that has one. What builds a
//! registration (its operations state, its runtime authority, its driver,
//! its entry) takes this type and no plain store handle, so a registration
//! cannot be built on the machine's own handle, or without a handle on a
//! machine that has a store, by leaving a call out.

use std::sync::Arc;

use meerkat_core::types::SessionId;

use crate::identifiers::LogicalRuntimeId;
use crate::store::RuntimeStore;
use crate::traits::RuntimeDriverError;

/// The store handle one registration writes through, or none for a
/// registration on a machine without a store. See the module docs.
#[derive(Clone)]
pub(super) struct RegistrationStore(Option<Arc<dyn RuntimeStore>>);

impl RegistrationStore {
    /// Ask `store`, the machine's own handle, for the handle a registration
    /// of `runtime_id` built now writes through.
    ///
    /// A store that keeps writer generations answers a handle stamped with
    /// the runtime's generation. A store that keeps none answers nothing,
    /// and the registration writes through `store` itself, as before. A
    /// machine without a store has no handle.
    pub(super) async fn open(
        store: Option<&Arc<dyn RuntimeStore>>,
        session_id: &SessionId,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Self, RuntimeDriverError> {
        let Some(store) = store else {
            return Ok(Self(None));
        };
        let stamped = store
            .open_runtime_generation(runtime_id)
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "failed to open the store's writer generation for session {session_id}: {error}"
                ))
            })?;
        Ok(Self(Some(stamped.unwrap_or_else(|| Arc::clone(store)))))
    }

    /// The handle of a registration that has no store, for a machine whose
    /// own handle is `store`: none. Refused when the machine has a store, so
    /// that a registration which persists nothing cannot be built there.
    pub(super) fn storeless(
        store: Option<&Arc<dyn RuntimeStore>>,
        session_id: &SessionId,
    ) -> Result<Self, RuntimeDriverError> {
        if store.is_some() {
            return Err(RuntimeDriverError::Internal(format!(
                "session {session_id} was to be registered without a store handle on a machine \
                 that has a store"
            )));
        }
        Ok(Self(None))
    }

    /// The handle, or `None` for a registration without a store.
    pub(super) fn handle(&self) -> Option<&Arc<dyn RuntimeStore>> {
        self.0.as_ref()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    fn session_and_runtime() -> (SessionId, LogicalRuntimeId) {
        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        (session_id, runtime_id)
    }

    // A store that keeps no writer generations answers no stamped handle,
    // and the registration writes through the machine's own handle, the very
    // one it wrote through before a store could keep generations.
    #[tokio::test]
    async fn a_store_without_generations_hands_back_the_machines_own_handle() {
        let store: Arc<dyn RuntimeStore> = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let (session_id, runtime_id) = session_and_runtime();

        let opened = RegistrationStore::open(Some(&store), &session_id, &runtime_id)
            .await
            .expect("a store without generations opens");

        let handle = opened
            .handle()
            .expect("a registration on a machine with a store has a handle");
        assert!(
            Arc::ptr_eq(handle, &store),
            "the registration writes through the machine's own handle"
        );
    }

    // A machine without a store has no handle to give, opened or named
    // storeless.
    #[tokio::test]
    async fn a_machine_without_a_store_has_no_handle() {
        let (session_id, runtime_id) = session_and_runtime();

        let opened = RegistrationStore::open(None, &session_id, &runtime_id)
            .await
            .expect("a machine without a store opens nothing");
        assert!(
            opened.handle().is_none(),
            "nothing is opened without a store"
        );

        let storeless = RegistrationStore::storeless(None, &session_id)
            .expect("a machine without a store registers without a handle");
        assert!(
            storeless.handle().is_none(),
            "a storeless registration has no handle"
        );
    }

    // On a machine that has a store no registration is built without a
    // handle: it would persist nothing.
    #[test]
    fn a_machine_with_a_store_refuses_a_registration_without_a_handle() {
        let store: Arc<dyn RuntimeStore> = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let (session_id, _) = session_and_runtime();

        let refused = RegistrationStore::storeless(Some(&store), &session_id).err();

        assert!(
            refused.is_some(),
            "a registration without a handle is refused on a machine that has a store"
        );
    }
}
