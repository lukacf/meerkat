//! The gating owner's state kept across restarts, in the realm's metadata
//! store (interim, until gating decisions become durable decisions of their
//! own).
//!
//! A runtime that keeps it (the stock gateways, and a runtime built with
//! `UnifiedRuntimeBuilder::keep_gating_state`) restores the gating owner's
//! exported state ([`crate::runtime::GatingStateSnapshot`]) from one realm
//! document before anything evaluates a gating action, and writes the state
//! back after every gating change and at shutdown, so pending approvals and
//! the bounded gating audit survive a restart. A store that keeps no realm
//! documents across restarts leaves gating in memory, as before. A stored
//! state this build cannot read or restore is left as it is, and the process
//! keeps gating in memory only: nothing it decides overwrites the stored
//! state.
//!
//! A launch that does not speak for its composition (a candidate) reads the
//! stored state and writes none of it: the store is the store of the launch
//! that speaks. Its owner is frozen
//! ([`crate::runtime::MetaRuntimeHandle::freeze_gating`]): it shows the
//! stored state as it is and changes none of it, so an approval whose
//! deadline has passed stays pending, in the store and in the candidate's
//! reads, until the launch that speaks applies its timeout.

use std::sync::{Arc, Weak};

use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use crate::runtime::{
    GatingStateSnapshot, MetaRuntimeHandle, PersistentMetadataStore, RecordRetention,
};

/// The realm document the gating owner's state is kept in.
pub(crate) const GATING_STATE_DOCUMENT: &str = "gating/state";

/// Writes the gating owner's state to the realm's metadata store.
pub(crate) struct GatingStatePersistence {
    store: Arc<dyn PersistentMetadataStore>,
    /// The document last written or restored, so an unchanged state is not
    /// written again. Writes are serialized on it.
    written: tokio::sync::Mutex<Option<String>>,
    /// Ends the writer task ([`Self::spawn`]) between two writes.
    stop: tokio::sync::Notify,
}

impl std::fmt::Debug for GatingStatePersistence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatingStatePersistence")
            .finish_non_exhaustive()
    }
}

impl GatingStatePersistence {
    /// The gating state `store` holds, `Some(None)` where it holds none
    /// yet. `None` where there is nothing to go by: the store keeps no realm
    /// documents across restarts, or the state could not be read, which is
    /// logged and leaves the stored state as it is.
    async fn stored(store: &Arc<dyn PersistentMetadataStore>) -> Option<Option<String>> {
        if store.realm_document_retention() != Some(RecordRetention::Durable) {
            return None;
        }
        match store.realm_document(GATING_STATE_DOCUMENT).await {
            Ok(document) => Some(document),
            Err(error) => {
                tracing::error!(
                    %error,
                    "the stored gating state could not be read; gating stays in memory in this \
                     process, and the stored state is left as it is"
                );
                None
            }
        }
    }

    /// Restore `owner`, a gating owner no action was evaluated on yet, from
    /// `store`: the persistence of the restored owner, or `None` when the
    /// process keeps gating in memory only (the store keeps no realm
    /// documents across restarts, or its gating state cannot be read or
    /// restored, which is logged and left as it is).
    pub(crate) async fn restore(
        store: &Arc<dyn PersistentMetadataStore>,
        owner: &mut MetaRuntimeHandle,
    ) -> Option<Arc<Self>> {
        let document = Self::stored(store).await?;
        if let Some(stored) = document.as_deref() {
            let restored = serde_json::from_str::<GatingStateSnapshot>(stored)
                .map_err(|error| error.to_string())
                .and_then(|snapshot| {
                    owner
                        .restore_gating_state(snapshot)
                        .map_err(|error| error.to_string())
                });
            if let Err(error) = restored {
                tracing::error!(
                    %error,
                    "the stored gating state could not be restored; gating stays in memory in \
                     this process, and the stored state is left as it is"
                );
                return None;
            }
        }
        // From here on the owner's state is kept across restarts, and its
        // audit reads say so.
        owner.set_gating_retention(RecordRetention::Durable);
        Some(Arc::new(Self {
            store: Arc::clone(store),
            written: tokio::sync::Mutex::new(document),
            stop: tokio::sync::Notify::new(),
        }))
    }

    /// Restore `owner`, a frozen gating owner
    /// ([`MetaRuntimeHandle::freeze_gating`]), from `store`, for a launch
    /// that reads the stored gating state and writes none of it: one that
    /// does not speak for its composition, whose store is the store of the
    /// launch that does. The owner then shows the stored state as it is,
    /// and its audit reads report the store's retention, `durable`: what
    /// they show is kept.
    ///
    /// Answers how many of the stored approvals are past their deadline:
    /// the stored state keeps them pending, and the launch that writes it
    /// applies their timeouts. `None` when nothing was read, as for
    /// [`Self::restore`]: the store keeps no realm documents across
    /// restarts, or its gating state cannot be read or restored, which is
    /// logged and left as it is.
    pub(crate) async fn restore_for_reads(
        store: &Arc<dyn PersistentMetadataStore>,
        owner: &mut MetaRuntimeHandle,
    ) -> Option<usize> {
        let past_deadline = match Self::stored(store).await? {
            // The store holds no gating state: none is past its deadline.
            None => 0,
            Some(stored) => {
                let restored = serde_json::from_str::<GatingStateSnapshot>(&stored)
                    .map_err(|error| error.to_string())
                    .and_then(|snapshot| {
                        let past_deadline = snapshot.pending_past_deadline();
                        owner
                            .restore_gating_state(snapshot)
                            .map(|()| past_deadline)
                            .map_err(|error| error.to_string())
                    });
                match restored {
                    Ok(past_deadline) => past_deadline,
                    Err(error) => {
                        tracing::error!(
                            %error,
                            "the stored gating state could not be restored; gating stays in \
                             memory in this process, and the stored state is left as it is"
                        );
                        return None;
                    }
                }
            }
        };
        owner.set_gating_retention(RecordRetention::Durable);
        Some(past_deadline)
    }

    /// Write the owner's state now, when it changed since the last write.
    /// A failed write is logged; the next change writes again.
    pub(crate) async fn persist(&self, owner: &tokio::sync::Mutex<MetaRuntimeHandle>) {
        let mut written = self.written.lock().await;
        let snapshot = owner.lock().await.gating_state_snapshot();
        let document = match serde_json::to_string(&snapshot) {
            Ok(document) => document,
            Err(error) => {
                tracing::warn!(%error, "the gating state could not be encoded");
                return;
            }
        };
        if written.as_deref() == Some(document.as_str()) {
            return;
        }
        match self
            .store
            .set_realm_document(GATING_STATE_DOCUMENT, Some(&document))
            .await
        {
            Ok(()) => *written = Some(document),
            Err(error) => tracing::warn!(
                %error,
                "the gating state could not be written; the next gating change writes it again"
            ),
        }
    }

    /// Write the owner's state at once and after every gating change, until
    /// [`Self::stop`], or until the owner is gone. `None` without a tokio
    /// runtime.
    pub(crate) fn spawn(
        self: &Arc<Self>,
        owner: Weak<tokio::sync::Mutex<MetaRuntimeHandle>>,
        mut changes: tokio::sync::broadcast::Receiver<()>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        let persistence = Arc::clone(self);
        Some(runtime.spawn(async move {
            loop {
                let Some(owner_now) = owner.upgrade() else {
                    return;
                };
                persistence.persist(&owner_now).await;
                drop(owner_now);
                tokio::select! {
                    biased;
                    () = persistence.stop.notified() => return,
                    change = changes.recv() => match change {
                        Ok(()) | Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => return,
                    },
                }
                // The wakes that queued meanwhile are covered by the next
                // write.
                loop {
                    match changes.try_recv() {
                        Ok(()) | Err(TryRecvError::Lagged(_)) => {}
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Closed) => return,
                    }
                }
            }
        }))
    }

    /// End the writer task after the write it is in, if any.
    pub(crate) fn stop(&self) {
        self.stop.notify_one();
    }

    /// Test seam: no write of the state goes on while the returned guard
    /// lives; a write that is asked for meanwhile waits for it.
    #[cfg(test)]
    pub(crate) async fn hold_writes_for_test(&self) -> tokio::sync::MutexGuard<'_, Option<String>> {
        self.written.lock().await
    }
}
