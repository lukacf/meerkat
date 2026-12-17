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
//! state this build cannot read or restore is left intact. The owner
//! refuses mutations until the host can recover the authoritative ledger.
//!
//! A launch that does not speak for its composition (a candidate) reads the
//! stored state and writes none of it: the store is the store of the launch
//! that speaks. Its owner is frozen
//! ([`crate::runtime::MetaRuntimeHandle::freeze_gating`]): it shows the
//! stored state as it is and changes none of it, so an approval whose
//! deadline has passed stays pending, in the store and in the candidate's
//! reads, until the launch that speaks applies its timeout.

use std::sync::{Arc, OnceLock, Weak};

use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use crate::runtime::{
    GatingResolutionNotice, GatingResolutionObserver, GatingStateSnapshot, MetaRuntimeHandle,
    MetadataStoreError, PersistentMetadataStore, RecordRetention,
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

/// How long the write the waiting ends are told after is left before it is
/// tried again, after a first failure, and the longest it is left between
/// two tries ([`EndsToldOnceStored`]).
const WRITE_TRIED_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(1);
const WRITE_TRIED_AGAIN_AT_MOST_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

/// One end of a gate that waits to be told, with the observer it is told
/// to.
struct WaitingEnd {
    notice: GatingResolutionNotice,
    observer: Arc<dyn GatingResolutionObserver>,
}

/// The ends that wait, and whether their task runs.
#[derive(Default)]
struct WaitingEnds {
    /// Oldest first: the order the gating owner decided them in.
    ends: std::collections::VecDeque<WaitingEnd>,
    /// Whether the one task that writes the state and tells the ends runs.
    /// It ends when no end waits; the next end starts it again.
    told_by_a_task: bool,
}

/// The ends of a runtime's gates that wait for the write that records them,
/// and the one task that makes that write and tells them.
///
/// The gating owner tells its observers of an end as it happens, and the
/// state that holds the record of that end (for an approval, the audit row
/// that says who approved) is written by a task of its own
/// ([`GatingStatePersistence::spawn`]). An observer told at once could act
/// on an approval before that write, and a process that ended between the
/// two would start again with the gate waiting, the effect made, and
/// nothing stored of who approved. So where a runtime keeps its gating
/// state across restarts, its gating owner hands the ends of an operation
/// over here instead of telling them ([`Self::take_in_order`]): the state
/// is written first, on a task of the runtime, and the observers are told
/// after it. A process that ends after the write starts again with the end
/// on record; one that ends before it starts again with the gate as it
/// was, and nothing done.
///
/// One task tells every end, to every observer, in the order the ends were
/// decided. The owner hands the ends over while it is held, by whichever
/// door the decision came, so an end has its place before the door lets go
/// of the owner: the Console's door, which hands its ends on after it has
/// released the owner, cannot hand two decisions over the wrong way round.
/// An escalation is told before the approval of the gate it escalated to,
/// whatever became of the write in between, so an observer that follows
/// gates (the memory steward re-keys a promotion to the successor of its
/// gate) is never told of the end of a gate before it was told how the
/// gate came to be. One write records every end that waits when the state
/// is read, and those are told after it.
///
/// While the state as it is now is not stored (the write fails) nobody is
/// told, whatever the end. The write is tried again, after a second at
/// first and then at longer intervals up to half a minute, and the ends
/// are told once each, in their order, after the write that succeeds. The
/// tries end with the owner, and with the last write a runtime makes at
/// its shutdown ([`GatingStatePersistence::persist_last`]): after that
/// write nothing is written and nobody is told. An end whose write never
/// succeeds in this process is told to nobody here: what waits on it waits
/// for a start whose stored state holds it.
///
/// An observer that panics while it is told costs its own telling of that
/// end and nothing else: the other observers are told of it, and every
/// observer of the ends after it.
///
/// A runtime that keeps its gating state in memory only has no stored
/// state to write: nothing is handed over here, and its observers are told
/// by the door that ended the gate, as they always were. So are the
/// observers of a launch that does not speak for its composition (a
/// candidate): the stored state is the state of the launch that speaks, a
/// candidate has no writer here, and nothing is written or tried again
/// there.
pub(crate) struct EndsToldOnceStored {
    /// Held weakly: the owner holds this.
    owner: Weak<tokio::sync::Mutex<MetaRuntimeHandle>>,
    writer: GatingStateWriter,
    /// The owner hands its ends over synchronously, while it is held; the
    /// write runs on the runtime this was made in. `None` without a tokio
    /// runtime, where nothing writes the state after a change either
    /// ([`GatingStatePersistence::spawn`]): nothing is handed over here
    /// then.
    handle: Option<tokio::runtime::Handle>,
    waiting: std::sync::Mutex<WaitingEnds>,
}

impl std::fmt::Debug for EndsToldOnceStored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EndsToldOnceStored").finish_non_exhaustive()
    }
}

/// Lowers the mark that the task runs where the task ends in a way it did
/// not choose (it is dropped with its runtime, or something in it panics):
/// the ends that wait are kept, and the next end starts a task again.
struct TaskRuns<'a> {
    ends: &'a EndsToldOnceStored,
    /// The task lowered the mark itself, under the lock of the ends.
    lowered: bool,
}

impl Drop for TaskRuns<'_> {
    fn drop(&mut self) {
        if !self.lowered {
            self.ends.waiting().told_by_a_task = false;
        }
    }
}

impl EndsToldOnceStored {
    /// The ends of the gates of `owner`, told once `writer` has stored
    /// them. Called inside the runtime whose task makes the writes.
    pub(crate) fn new(
        owner: Weak<tokio::sync::Mutex<MetaRuntimeHandle>>,
        writer: GatingStateWriter,
    ) -> Self {
        Self {
            owner,
            writer,
            handle: tokio::runtime::Handle::try_current().ok(),
            waiting: std::sync::Mutex::new(WaitingEnds::default()),
        }
    }

    pub(crate) fn writer(&self) -> Option<Arc<GatingStatePersistence>> {
        self.writer.get().cloned()
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, WaitingEnds> {
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Take the ends `notices` of one operation of the gating owner, for
    /// `observers`, behind the ends that wait: each observer is told of
    /// each once the writer has stored it, after every end taken before.
    /// Called by the owner while it is held, so the ends are taken in the
    /// order they were decided. Starts the task that writes and tells where
    /// it does not run.
    ///
    /// False where this runtime has no writer of its gating state: nothing
    /// is taken, and the ends are told by the door that ended the gate.
    pub(crate) fn take_in_order(
        self: &Arc<Self>,
        notices: &[GatingResolutionNotice],
        observers: &[Arc<dyn GatingResolutionObserver>],
    ) -> bool {
        let (Some(writer), Some(handle)) = (self.writer.get(), self.handle.as_ref()) else {
            return false;
        };
        if notices.is_empty() || observers.is_empty() {
            return true;
        }
        let starts_the_task = {
            let mut waiting = self.waiting();
            for notice in notices {
                for observer in observers {
                    waiting.ends.push_back(WaitingEnd {
                        notice: notice.clone(),
                        observer: Arc::clone(observer),
                    });
                }
            }
            !std::mem::replace(&mut waiting.told_by_a_task, true)
        };
        if starts_the_task {
            let ends = Arc::clone(self);
            let writer = Arc::clone(writer);
            handle.spawn(async move { ends.write_and_tell(writer).await });
        }
        true
    }

    /// Leave the ends that wait untold, and lower the mark that the task
    /// runs: the owner is gone, or the runtime has made its last write.
    fn leave_untold(&self, why: &str) {
        let untold = {
            let mut waiting = self.waiting();
            waiting.told_by_a_task = false;
            std::mem::take(&mut waiting.ends)
        };
        tracing::warn!(
            untold = untold.len(),
            approvals = untold.iter().filter(|end| end.notice.approved).count(),
            why,
            "ends of gating requests are told to no observer in this process: the gating state \
             that records them is not written any more; a start whose stored gating state holds \
             them acts on them"
        );
    }

    /// The task: write the state, tell the ends it records in their order,
    /// until no end waits.
    async fn write_and_tell(self: Arc<Self>, writer: Arc<GatingStatePersistence>) {
        let mut runs = TaskRuns {
            ends: &self,
            lowered: false,
        };
        let mut tried_again_after = WRITE_TRIED_AGAIN_AFTER;
        let mut failed_before = false;
        loop {
            // An end is taken here after the owner's state holds it, so the
            // state read by the write below records every end that waits
            // now. The ends that come while the write is made wait for the
            // next one.
            let recorded = {
                let mut waiting = self.waiting();
                if waiting.ends.is_empty() {
                    waiting.told_by_a_task = false;
                    runs.lowered = true;
                    return;
                }
                waiting.ends.len()
            };
            if writer.has_made_its_last_write() {
                self.leave_untold("the runtime has made its last write of the gating state");
                runs.lowered = true;
                return;
            }
            let Some(owner) = self.owner.upgrade() else {
                self.leave_untold("the gating owner is gone");
                runs.lowered = true;
                return;
            };
            let stored = writer.persist(&owner).await;
            drop(owner);
            if stored {
                failed_before = false;
                tried_again_after = WRITE_TRIED_AGAIN_AFTER;
                for _ in 0..recorded {
                    let Some(end) = self.waiting().ends.pop_front() else {
                        break;
                    };
                    // An observer that panics costs its own telling of this
                    // end: the ends that wait are told to the others.
                    let told = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        end.observer.on_gating_resolution(&end.notice);
                    }));
                    if told.is_err() {
                        tracing::error!(
                            pending_id = %end.notice.pending_id,
                            cause = %end.notice.cause,
                            "an observer of the ends of gating requests panicked while it was \
                             told of this end; the other observers, and the ends after it, are \
                             told as usual"
                        );
                    }
                }
                continue;
            }
            if writer.has_made_its_last_write() {
                self.leave_untold("the runtime has made its last write of the gating state");
                runs.lowered = true;
                return;
            }
            if !failed_before {
                failed_before = true;
                let approvals = self
                    .waiting()
                    .ends
                    .iter()
                    .filter(|end| end.notice.approved)
                    .count();
                if approvals > 0 {
                    tracing::error!(
                        waiting = recorded,
                        approvals,
                        "gating requests ended, approvals among them, and the gating state \
                         that records the ends is not stored (its write failed); no observer \
                         is told of them until a write succeeds, and the write is tried again"
                    );
                } else {
                    tracing::warn!(
                        waiting = recorded,
                        "gating requests ended, and the gating state that records the ends is \
                         not stored (its write failed); no observer is told of them until a \
                         write succeeds, and the write is tried again"
                    );
                }
            }
            tokio::time::sleep(tried_again_after).await;
            tried_again_after = (tried_again_after * 2).min(WRITE_TRIED_AGAIN_AT_MOST_AFTER);
        }
    }
}

/// The state a reader sees and the version its first write must replace.
/// Document stores compare the whole body. SQLite compares the head of
/// its private row representation, read in the same transaction.
pub(crate) struct Stored {
    pub(crate) snapshot: Option<GatingStateSnapshot>,
    pub(crate) edits: crate::runtime::GatingEdits,
    pub(crate) stamp: Option<Arc<str>>,
}

impl Stored {
    pub(crate) fn from_document(document: Option<String>) -> Result<Self, MetadataStoreError> {
        let snapshot = document
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| MetadataStoreError::Decode(e.to_string()))?;
        Ok(Self {
            snapshot,
            stamp: document.map(Arc::from),
            edits: crate::runtime::GatingEdits::default(),
        })
    }
}

/// The CAS preimage and corresponding revision advance together only
/// on a successful commit. The encoder can be discarded at any time.
#[derive(Default)]
struct WriterState {
    stamp: Option<Arc<str>>,
    revision: Option<u64>,
    encoder: crate::runtime::GatingSnapshotEncoder,
}

/// Writes the gating owner's state to the realm's metadata store.
pub(crate) struct GatingStatePersistence {
    store: Arc<dyn PersistentMetadataStore>,
    /// Writes are serialized on the last confirmed version.
    written: tokio::sync::Mutex<WriterState>,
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
    /// A snapshot and the CAS preimage from the same read. A store with
    /// no document yet returns an empty snapshot and an absent version.
    async fn stored(store: &Arc<dyn PersistentMetadataStore>) -> Option<Stored> {
        if store.realm_document_retention() != Some(RecordRetention::Durable) {
            return None;
        }
        let result = if let Some(rows) = Arc::clone(store).approval_row_writer() {
            rows.stored().await
        } else {
            store
                .realm_document(GATING_STATE_DOCUMENT)
                .await
                .and_then(Stored::from_document)
        };
        match result {
            Ok(stored) => Some(stored),
            Err(error) => {
                tracing::error!(%error,"the stored approval ledger could not be read, changes are disabled");
                None
            }
        }
    }

    /// Restore `owner`, a gating owner no action was evaluated on yet, from
    /// `store`. A process-only store needs no writer. Failure to read or
    /// restore durable data leaves the owner frozen and the store untouched.
    pub(crate) async fn restore(
        store: &Arc<dyn PersistentMetadataStore>,
        owner: &mut MetaRuntimeHandle,
    ) -> Option<Arc<Self>> {
        let Some(document) = Self::stored(store).await else {
            if store.realm_document_retention() == Some(RecordRetention::Durable) {
                owner.mark_gating_store_unavailable();
            }
            return None;
        };
        if let Some(snapshot) = document.snapshot
            && let Err(error) = owner.restore_gating_rows(snapshot, document.edits)
        {
            owner.mark_gating_store_unavailable();
            tracing::error!(%error, "cannot restore the approval ledger, changes are disabled");
            return None;
        }
        // From here on the owner's state is kept across restarts, and its
        // audit reads say so.
        owner.set_gating_retention(RecordRetention::Durable);
        Some(Arc::new(Self {
            store: Arc::clone(store),
            written: tokio::sync::Mutex::new(WriterState {
                stamp: document.stamp,
                ..Default::default()
            }),
            stop: tokio::sync::Notify::new(),
            last_write_made: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            fail_writes: std::sync::atomic::AtomicBool::new(false),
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
        let past_deadline = match Self::stored(store).await?.snapshot {
            None => 0,
            Some(snapshot) => {
                let past_deadline = snapshot.pending_past_deadline();
                if let Err(error) = owner.restore_gating_state(snapshot) {
                    tracing::error!(%error, "the stored gating state could not be restored, leaving it intact");
                    return None;
                }
                past_deadline
            }
        };
        owner.set_gating_retention(RecordRetention::Durable);
        Some(past_deadline)
    }

    /// Write the owner's state now, when it changed since the last write.
    /// A failed write is logged; the next change writes again. Answers
    /// whether the store has committed through the revision this call read.
    ///
    /// After the last write of a runtime that shuts down
    /// ([`Self::persist_last`]) nothing is written: a state that changed
    /// since is not stored, and the answer says so.
    pub(crate) async fn persist(
        self: &Arc<Self>,
        owner: &Arc<tokio::sync::Mutex<MetaRuntimeHandle>>,
    ) -> bool {
        self.commit(owner, false).await
    }

    /// The last write of a runtime that shuts down: the owner's state is
    /// written once more, and this writer writes nothing after it, whether
    /// or not that write succeeded. What the owner does after it is not
    /// stored: the stored state is what the next start reads.
    pub(crate) async fn persist_last(
        self: &Arc<Self>,
        owner: &Arc<tokio::sync::Mutex<MetaRuntimeHandle>>,
    ) -> bool {
        self.commit(owner, true).await
    }

    /// Whether this writer has made its last write ([`Self::persist_last`]).
    pub(crate) fn has_made_its_last_write(&self) -> bool {
        self.last_write_made
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    // A caller can disappear between the store committing and this writer
    // observing its new version. Keep the write and its local acknowledgement
    // together even when the caller drops its future. The writer mutex
    // serializes commits and lets concurrent waiters reuse one snapshot.
    async fn commit(
        self: &Arc<Self>,
        owner: &Arc<tokio::sync::Mutex<MetaRuntimeHandle>>,
        last: bool,
    ) -> bool {
        let writer = Arc::clone(self);
        let owner = Arc::clone(owner);
        tokio::spawn(async move { writer.write(&owner, last).await })
            .await
            .unwrap_or(false)
    }

    async fn write(&self, owner: &tokio::sync::Mutex<MetaRuntimeHandle>, last: bool) -> bool {
        // A burst can queue many callers behind one store write. Bind
        // each waiter to its own revision before joining the queue. Once a
        // preceding write covers it, unrelated newer work belongs to its
        // own waiters. Chasing the newest revision on every wake would
        // serialize one whole snapshot per caller under sustained load.
        // Shutdown always drains the latest state under the writer lock.
        let (mut written, required) = match self.written.try_lock() {
            Ok(written) => (written, None),
            Err(_) if last => (self.written.lock().await, None),
            Err(_) => {
                let Some(through) = owner.lock().await.gating_commit_revision() else {
                    return false;
                };
                (self.written.lock().await, Some(through))
            }
        };
        // Read and set under `written`, which serializes the writes: a
        // write is before the last one or after it.
        let after_the_last = if last {
            self.last_write_made
                .swap(true, std::sync::atomic::Ordering::SeqCst)
        } else {
            self.has_made_its_last_write()
        };
        let mut gate = owner.lock().await;
        let Some(revision) = gate.gating_commit_revision() else {
            return false;
        };
        if written
            .revision
            .is_some_and(|stored| stored >= required.unwrap_or(revision))
        {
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
        let delta = gate.gating_commit_rows(written.revision);
        drop(gate);
        let result = if let Some(rows) = Arc::clone(&self.store).approval_row_writer() {
            rows.write(written.stamp.clone(), delta).await
        } else {
            self.write_snapshot(&mut written, delta).await
        };
        match result {
            Ok(Some(stamp)) => {
                written.stamp = Some(stamp);
                written.revision = Some(revision);
                true
            }
            Ok(None) => {
                owner.lock().await.mark_gating_store_unavailable();
                tracing::error!("approval writer superseded, changes are disabled");
                false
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

    async fn write_snapshot(
        &self,
        written: &mut WriterState,
        delta: crate::runtime::GatingDelta,
    ) -> Result<Option<Arc<str>>, MetadataStoreError> {
        // Serialization and durable I/O run outside the module owner.
        let mut encoder = std::mem::take(&mut written.encoder);
        let document: Arc<str> = match tokio::task::spawn_blocking(move || {
            let encoded = encoder.encode(delta).map(Arc::from);
            (encoder, encoded)
        })
        .await
        {
            Ok((encoder, Ok(document))) => {
                written.encoder = encoder;
                document
            }
            Ok((_, Err(error))) => return Err(MetadataStoreError::Decode(error.to_string())),
            Err(error) => {
                return Err(MetadataStoreError::Io(format!(
                    "approval encoder stopped: {error}"
                )));
            }
        };
        if written.stamp.as_deref() == Some(document.as_ref()) {
            return Ok(Some(document));
        }
        let committed = Arc::clone(&self.store)
            .compare_exchange_realm_document(
                GATING_STATE_DOCUMENT,
                written.stamp.clone(),
                Arc::clone(&document),
            )
            .await?;
        Ok(committed.then_some(document))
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
    pub(crate) async fn hold_writes_for_test(&self) -> impl Drop + '_ {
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

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::runtime::{GatingEvaluateRequest, GatingRiskTier, SqliteMetadataStore};

    fn fixture() -> MetaRuntimeHandle {
        crate::start_meta_runtime(
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "approval-burst".into(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            vec![],
            std::time::Duration::from_secs(1),
        )
        .unwrap()
    }

    fn hold(owner: &mut MetaRuntimeHandle) -> String {
        owner
            .evaluate_gating_action(GatingEvaluateRequest {
                action: "Deploy".into(),
                actor_id: "worker".into(),
                risk_tier: GatingRiskTier::R3,
                rationale: None,
                requested_approver: Some("person:owner".into()),
                approval_recipient: None,
                approval_channel: None,
                approval_timeout_ms: Some(600_000),
                entity: None,
                topic: None,
            })
            .pending_id
            .expect("held action")
    }

    #[tokio::test]
    async fn queued_waiters_do_not_depend_on_a_later_unrelated_write() {
        let dir = tempfile::tempdir().unwrap();
        let db: Arc<dyn PersistentMetadataStore> =
            Arc::new(SqliteMetadataStore::open(dir.path().join("approvals.sqlite")).unwrap());
        let mut gate = fixture();
        let writer = GatingStatePersistence::restore(&db, &mut gate)
            .await
            .unwrap();
        let one = hold(&mut gate);
        let owner = Arc::new(tokio::sync::Mutex::new(gate));
        let blocked = writer.hold_writes_for_test().await;
        let first = writer.write(&owner, false);
        let second = writer.write(&owner, false);
        tokio::pin!(first, second);
        assert!(futures::poll!(first.as_mut()).is_pending());
        let two = hold(&mut *owner.lock().await);
        assert!(futures::poll!(second.as_mut()).is_pending());
        drop(blocked);

        // The first snapshot includes both admissions. Before the second
        // task can resume, accept a third request and fail all new writes.
        assert!(first.await);
        let _third = hold(&mut *owner.lock().await);
        writer.fail_writes_for_test(true);
        assert!(second.await);
        assert!(!writer.persist(&owner).await);
        assert!(!writer.persist_last(&owner).await);
        writer.fail_writes_for_test(false);
        assert!(!writer.persist(&owner).await);
        let stored = db
            .realm_document(GATING_STATE_DOCUMENT)
            .await
            .unwrap()
            .unwrap();
        let restored: GatingStateSnapshot = serde_json::from_str(&stored).unwrap();
        let ids: Vec<_> = restored
            .pending
            .into_iter()
            .map(|row| row.pending_id)
            .collect();
        assert_eq!(ids, [one, two]);
    }

    async fn persisted(db: &Arc<dyn PersistentMetadataStore>) -> GatingStateSnapshot {
        let body = db
            .realm_document(GATING_STATE_DOCUMENT)
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&body).unwrap()
    }

    #[tokio::test]
    async fn sqlite_updates_only_changed_approval_rows_and_rebuilds_after_a_failed_transaction() {
        use crate::runtime::{GatingDecideRequest, GatingDecision};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.sqlite");
        let db: Arc<dyn PersistentMetadataStore> =
            Arc::new(SqliteMetadataStore::open(&path).unwrap());
        let mut gate = fixture();
        let writer = GatingStatePersistence::restore(&db, &mut gate)
            .await
            .unwrap();
        let ids: Vec<_> = (0..512).map(|_| hold(&mut gate)).collect();
        let owner = Arc::new(tokio::sync::Mutex::new(gate));
        assert!(writer.persist(&owner).await);
        assert_eq!(
            persisted(&db).await,
            owner.lock().await.gating_state_snapshot()
        );
        // Count physical changes on the existing table. One rejection
        // touches one action, one circular audit slot and one head, even
        // with 512 pending requests. Nothing else may be rewritten.
        let inspector = rusqlite::Connection::open(&path).unwrap();
        inspector.execute_batch("
            CREATE TABLE observed (key TEXT);
            CREATE TRIGGER counted_update AFTER UPDATE ON meta_metadata BEGIN INSERT INTO observed VALUES (NEW.key); END;
            CREATE TRIGGER counted_insert AFTER INSERT ON meta_metadata BEGIN INSERT INTO observed VALUES (NEW.key); END;
            CREATE TRIGGER counted_delete AFTER DELETE ON meta_metadata BEGIN INSERT INTO observed VALUES (OLD.key); END;
        ").unwrap();
        // Simulate an ordinary restart. A new writer must claim the
        // previous version, but it must not rewrite 512 live actions
        // and a full audit ring just to take ownership.
        let mut restarted = fixture();
        let writer = GatingStatePersistence::restore(&db, &mut restarted)
            .await
            .unwrap();
        let owner = Arc::new(tokio::sync::Mutex::new(restarted));
        assert!(writer.persist(&owner).await);
        let changed: Vec<String> = inspector
            .prepare("SELECT key FROM observed")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(changed, ["realm_document/gating/state"]);
        inspector.execute("DELETE FROM observed", []).unwrap();
        let reject = |id: &str| GatingDecideRequest {
            pending_id: id.into(),
            approver_id: "person:owner".into(),
            decision: GatingDecision::Reject,
            reason: None,
        };
        owner
            .lock()
            .await
            .decide_gating_action(reject(&ids[11]))
            .unwrap();
        assert!(writer.persist(&owner).await);
        let count: usize = inspector
            .query_row("SELECT count(*) FROM observed", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 3);
        let stored = persisted(&db).await;
        assert_eq!(stored, owner.lock().await.gating_state_snapshot());
        assert_eq!(
            db.realm_document_keys("").await.unwrap(),
            [GATING_STATE_DOCUMENT]
        );
        // Fail after the row edits. The old head AND old rows must
        // survive. Accept another edit before retrying the first one.
        inspector.execute_batch("
            CREATE TRIGGER refuse_head BEFORE UPDATE ON meta_metadata
              WHEN NEW.key='realm_document/gating/state' BEGIN SELECT RAISE(ABORT,'test failure'); END;
        ").unwrap();
        owner
            .lock()
            .await
            .decide_gating_action(reject(&ids[4]))
            .unwrap();
        assert!(!writer.persist(&owner).await);
        assert_eq!(persisted(&db).await, stored);
        inspector
            .execute_batch("DROP TRIGGER refuse_head;")
            .unwrap();
        hold(&mut *owner.lock().await);
        assert!(writer.persist(&owner).await);
        assert_eq!(
            persisted(&db).await,
            owner.lock().await.gating_state_snapshot()
        );

        // Change more than an audit window between commits. The full
        // tail replaces the old one, and an evicted closed chain stays gone.
        let mut gate = owner.lock().await;
        for id in ids.iter().skip(12) {
            gate.decide_gating_action(reject(id)).unwrap();
        }
        for _ in 0..17 {
            let id = hold(&mut gate);
            gate.decide_gating_action(reject(&id)).unwrap();
        }
        drop(gate);
        assert!(writer.persist(&owner).await);
        let mut recovered = fixture();
        let reopened: Arc<dyn PersistentMetadataStore> =
            Arc::new(SqliteMetadataStore::open(&path).unwrap());
        let snapshot = persisted(&reopened).await;
        assert_eq!(snapshot, owner.lock().await.gating_state_snapshot());
        let resumed = GatingStatePersistence::restore(&reopened, &mut recovered)
            .await
            .unwrap();
        assert_eq!(
            recovered.list_gating_pending(),
            owner.lock().await.list_gating_pending()
        );
        // Gaps in both ordinal sequences, plus a wrapped audit. Commit
        // immediately on restart, before the initial head exchange.
        recovered.decide_gating_action(reject(&ids[1])).unwrap();
        hold(&mut recovered);
        let next = Arc::new(tokio::sync::Mutex::new(recovered));
        assert!(resumed.persist(&next).await);
        assert_eq!(
            persisted(&db).await,
            next.lock().await.gating_state_snapshot()
        );
        inspector
            .execute(
                "DELETE FROM meta_metadata WHERE key='approval_rows/audit/0'",
                [],
            )
            .unwrap();
        let mut invalid = fixture();
        assert!(
            GatingStatePersistence::restore(&reopened, &mut invalid)
                .await
                .is_none()
        );
        assert!(invalid.gating_commit_revision().is_none());
    }

    #[tokio::test]
    async fn a_competing_approval_writer_or_an_import_invalidates_the_exact_row_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("approvals.sqlite");
        let open = || -> Arc<dyn PersistentMetadataStore> {
            Arc::new(SqliteMetadataStore::open(&path).unwrap())
        };
        let first = open();
        let mut gate = fixture();
        let writer = GatingStatePersistence::restore(&first, &mut gate)
            .await
            .unwrap();
        hold(&mut gate);
        let active = Arc::new(tokio::sync::Mutex::new(gate));
        assert!(writer.persist(&active).await);

        let other = open();
        let mut recovered = fixture();
        let stale = GatingStatePersistence::restore(&other, &mut recovered)
            .await
            .unwrap();
        hold(&mut *active.lock().await);
        assert!(writer.persist(&active).await);
        hold(&mut recovered);
        let loser = Arc::new(tokio::sync::Mutex::new(recovered));
        assert!(!stale.persist(&loser).await);
        assert!(loser.lock().await.gating_commit_revision().is_none());
        assert_eq!(
            persisted(&other).await,
            active.lock().await.gating_state_snapshot()
        );

        let body = first
            .realm_document(GATING_STATE_DOCUMENT)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !Arc::clone(&other)
                .compare_exchange_realm_document(
                    GATING_STATE_DOCUMENT,
                    None,
                    Arc::from("unrelated")
                )
                .await
                .unwrap()
        );
        assert!(
            Arc::clone(&other)
                .compare_exchange_realm_document(
                    GATING_STATE_DOCUMENT,
                    Some(Arc::from(body.as_str())),
                    Arc::from(body.as_str())
                )
                .await
                .unwrap()
        );
        hold(&mut *active.lock().await);
        assert!(!writer.persist(&active).await);
        assert_eq!(
            first.realm_document(GATING_STATE_DOCUMENT).await.unwrap(),
            Some(body)
        );
        other
            .set_realm_document(GATING_STATE_DOCUMENT, None)
            .await
            .unwrap();
        assert!(
            first
                .realm_document(GATING_STATE_DOCUMENT)
                .await
                .unwrap()
                .is_none()
        );
    }
}
