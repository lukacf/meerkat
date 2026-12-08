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

use std::sync::{Arc, OnceLock, Weak};

use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use crate::runtime::{
    GatingResolutionNotice, GatingResolutionObserver, GatingStateSnapshot, MetaRuntimeHandle,
    PersistentMetadataStore, RecordRetention,
};

/// The realm document the gating owner's state is kept in.
pub(crate) const GATING_STATE_DOCUMENT: &str = "gating/state";

/// Whether the store holds the gating owner's state as it is now
/// ([`crate::UnifiedRuntime::store_gating_state`]): what a component asks
/// before it acts on the end of a gate, so the record of that end is
/// stored before its effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GatingStateStored {
    /// The store holds it.
    Stored,
    /// The runtime keeps its gating state in memory only, or does not speak
    /// for its composition: it has no stored state of its own to write.
    NotKept,
    /// The runtime keeps its gating state across restarts, and the state as
    /// it is now is not stored: the write failed, or the runtime has made
    /// its last write, at its shutdown, and the state changed after it.
    NotStored,
}

/// The writer of a runtime's gating state, from when the runtime keeps that
/// state across restarts. Empty until then, and for good in a runtime that
/// keeps its gating state in memory only and in a launch that does not
/// speak for its composition.
pub(crate) type GatingStateWriter = Arc<OnceLock<Arc<GatingStatePersistence>>>;

/// How long an observer's write is left before it is tried again, after the
/// first failure, and the longest it is left between two tries
/// ([`ToldOnceStored`]).
const WRITE_TRIED_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(1);
const WRITE_TRIED_AGAIN_AT_MOST_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

/// An observer of the ends of gates that is told of an end once the store
/// holds the record of it.
///
/// The gating owner tells its observers of an end as it happens, and the
/// state that holds the record of that end (for an approval, the audit row
/// that says who approved) is written by a task of its own
/// ([`GatingStatePersistence::spawn`]). An observer told at once could act
/// on an approval before that write, and a process that ended between the
/// two would start again with the gate waiting, the effect made, and
/// nothing stored of who approved. So a runtime tells each observer through
/// this one: where it keeps its gating state across restarts, the state is
/// written first, on a task of the runtime, and the observer is told after
/// it. A process that ends after the write starts again with the end on
/// record; one that ends before it starts again with the gate as it was,
/// and nothing done.
///
/// While the state as it is now is not stored (the write fails) the
/// observer is not told, whatever the end. The write is tried again, after
/// a second at first and then at longer intervals up to half a minute,
/// and the observer is told once, with the same end, after the write that
/// succeeds. The tries end with the owner, and with the last write a
/// runtime makes at its shutdown ([`GatingStatePersistence::persist_last`]):
/// after that write nothing is written and nobody is told. An end whose
/// write never succeeds in this process is told to nobody here: what waits
/// on it waits for a start whose stored state holds it.
///
/// A runtime that keeps its gating state in memory only has no stored
/// state to write, and its observers are told inside the call that ends
/// the gate, as they always were. So are the observers of a launch that
/// does not speak for its composition (a candidate): the stored state is
/// the state of the launch that speaks, a candidate is handed no writer,
/// and nothing is written or tried again there.
pub(crate) struct ToldOnceStored {
    observer: Arc<dyn GatingResolutionObserver>,
    /// Held weakly: the owner holds this observer.
    owner: Weak<tokio::sync::Mutex<MetaRuntimeHandle>>,
    writer: GatingStateWriter,
    /// The owner tells of an end synchronously, inside its lock; the write
    /// runs on the runtime this observer was registered in. `None` without
    /// a tokio runtime, where nothing writes the state after a change
    /// either ([`GatingStatePersistence::spawn`]): the observer is then
    /// told at once.
    handle: Option<tokio::runtime::Handle>,
}

impl ToldOnceStored {
    /// `observer`, told of the ends of the gates of `owner` once `writer`
    /// has stored them. Called inside the runtime whose tasks make the
    /// writes.
    pub(crate) fn new(
        observer: Arc<dyn GatingResolutionObserver>,
        owner: Weak<tokio::sync::Mutex<MetaRuntimeHandle>>,
        writer: GatingStateWriter,
    ) -> Self {
        Self {
            observer,
            owner,
            writer,
            handle: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

impl GatingResolutionObserver for ToldOnceStored {
    fn on_gating_resolution(&self, notice: &GatingResolutionNotice) {
        let (Some(writer), Some(handle)) = (self.writer.get(), self.handle.as_ref()) else {
            self.observer.on_gating_resolution(notice);
            return;
        };
        let writer = Arc::clone(writer);
        let observer = Arc::clone(&self.observer);
        let owner = Weak::clone(&self.owner);
        let notice = notice.clone();
        handle.spawn(async move {
            let mut tried_again_after = WRITE_TRIED_AGAIN_AFTER;
            let mut failed_before = false;
            loop {
                if writer.has_made_its_last_write() {
                    // The runtime is shutting down and has written its
                    // gating state for the last time: nothing is written
                    // after that, and nobody is told. The stored state is
                    // what the next start reads.
                    tracing::info!(
                        pending_id = %notice.pending_id,
                        cause = %notice.cause,
                        "this gating request ended, and the runtime has made its last write of \
                         the gating state; no observer is told of the end in this process, and \
                         a start whose stored gating state holds it acts on it"
                    );
                    return;
                }
                let Some(owner_now) = owner.upgrade() else {
                    // The owner is gone, and with it the state this end
                    // was read from: nobody is told here.
                    tracing::warn!(
                        pending_id = %notice.pending_id,
                        cause = %notice.cause,
                        "this gating request ended, and its gating owner is gone before the \
                         state that records the end was written; no observer is told of it in \
                         this process"
                    );
                    return;
                };
                let stored = writer.persist(&owner_now).await;
                drop(owner_now);
                if stored {
                    observer.on_gating_resolution(&notice);
                    return;
                }
                if !failed_before {
                    failed_before = true;
                    if notice.approved {
                        tracing::error!(
                            pending_id = %notice.pending_id,
                            "this gating request was approved, and the gating state that \
                             records the approval is not stored (its write failed); no observer \
                             is told of the approval until a write succeeds, and the write is \
                             tried again"
                        );
                    } else {
                        tracing::warn!(
                            pending_id = %notice.pending_id,
                            cause = %notice.cause,
                            "this gating request ended, and the gating state that records its \
                             end is not stored (its write failed); no observer is told of the \
                             end until a write succeeds, and the write is tried again"
                        );
                    }
                }
                tokio::time::sleep(tried_again_after).await;
                tried_again_after = (tried_again_after * 2).min(WRITE_TRIED_AGAIN_AT_MOST_AFTER);
            }
        });
    }
}

/// Writes the gating owner's state to the realm's metadata store.
pub(crate) struct GatingStatePersistence {
    store: Arc<dyn PersistentMetadataStore>,
    /// The document last written or restored, so an unchanged state is not
    /// written again. Writes are serialized on it.
    written: tokio::sync::Mutex<Option<String>>,
    /// Ends the writer task ([`Self::spawn`]) between two writes.
    stop: tokio::sync::Notify,
    /// Set by the last write ([`Self::persist_last`]), under `written`: no
    /// write is made after it.
    last_write_made: std::sync::atomic::AtomicBool,
    /// Test seam ([`Self::fail_writes_for_test`]).
    #[cfg(test)]
    fail_writes: std::sync::atomic::AtomicBool,
}

impl std::fmt::Debug for GatingStatePersistence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatingStatePersistence")
            .finish_non_exhaustive()
    }
}

impl GatingStatePersistence {
    /// Restore `owner`, a gating owner no action was evaluated on yet, from
    /// `store`: the persistence of the restored owner, or `None` when the
    /// process keeps gating in memory only (the store keeps no realm
    /// documents across restarts, or its gating state cannot be read or
    /// restored, which is logged and left as it is).
    pub(crate) async fn restore(
        store: &Arc<dyn PersistentMetadataStore>,
        owner: &mut MetaRuntimeHandle,
    ) -> Option<Arc<Self>> {
        if store.realm_document_retention() != Some(RecordRetention::Durable) {
            return None;
        }
        let document = match store.realm_document(GATING_STATE_DOCUMENT).await {
            Ok(document) => document,
            Err(error) => {
                tracing::error!(
                    %error,
                    "the stored gating state could not be read; gating stays in memory in this \
                     process, and the stored state is left as it is"
                );
                return None;
            }
        };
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
            last_write_made: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            fail_writes: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    /// Write the owner's state now, when it changed since the last write.
    /// A failed write is logged; the next change writes again. Answers
    /// whether the store holds the owner's state as this call read it.
    ///
    /// After the last write of a runtime that shuts down
    /// ([`Self::persist_last`]) nothing is written: a state that changed
    /// since is not stored, and the answer says so.
    pub(crate) async fn persist(&self, owner: &tokio::sync::Mutex<MetaRuntimeHandle>) -> bool {
        self.write(owner, false).await
    }

    /// The last write of a runtime that shuts down: the owner's state is
    /// written once more, and this writer writes nothing after it, whether
    /// or not that write succeeded. What the owner does after it is not
    /// stored: the stored state is what the next start reads.
    pub(crate) async fn persist_last(&self, owner: &tokio::sync::Mutex<MetaRuntimeHandle>) -> bool {
        self.write(owner, true).await
    }

    /// Whether this writer has made its last write ([`Self::persist_last`]).
    pub(crate) fn has_made_its_last_write(&self) -> bool {
        self.last_write_made
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn write(&self, owner: &tokio::sync::Mutex<MetaRuntimeHandle>, last: bool) -> bool {
        let mut written = self.written.lock().await;
        // Read and set under `written`, which serializes the writes: a
        // write is before the last one or after it.
        let after_the_last = if last {
            self.last_write_made
                .swap(true, std::sync::atomic::Ordering::SeqCst)
        } else {
            self.has_made_its_last_write()
        };
        let snapshot = owner.lock().await.gating_state_snapshot();
        let document = match serde_json::to_string(&snapshot) {
            Ok(document) => document,
            Err(error) => {
                tracing::warn!(%error, "the gating state could not be encoded");
                return false;
            }
        };
        if written.as_deref() == Some(document.as_str()) {
            return true;
        }
        if after_the_last {
            return false;
        }
        #[cfg(test)]
        if self.fail_writes.load(std::sync::atomic::Ordering::SeqCst) {
            tracing::warn!("the gating state was not written: a test made the write fail");
            return false;
        }
        match self
            .store
            .set_realm_document(GATING_STATE_DOCUMENT, Some(&document))
            .await
        {
            Ok(()) => {
                *written = Some(document);
                true
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    "the gating state could not be written; the next gating change writes it again"
                );
                false
            }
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

    /// Test seam: while `fail` is set, the write of a state that changed
    /// fails as one the store refused, and the state last written stays
    /// stored.
    #[cfg(test)]
    pub(crate) fn fail_writes_for_test(&self, fail: bool) {
        self.fail_writes
            .store(fail, std::sync::atomic::Ordering::SeqCst);
    }
}
