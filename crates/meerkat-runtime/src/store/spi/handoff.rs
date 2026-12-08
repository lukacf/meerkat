//! Which calls wait for a lock of the realm, and how a lock is let go.
//!
//! The scope cells and an adapter's gate are tokio locks: at its release a
//! lock goes to the call that queued first, and that call's task is woken
//! where the release was made (see [`crate::store::release_thread`]). So a
//! release with a call queued behind it is made on the release thread, when
//! the releasing thread belongs to a multi-thread runtime, and a release
//! with nothing queued is made in place, complete when it returns.
//!
//! The record counts, per lock, the calls that are in its queue. The count
//! is exact for the decision a release makes:
//!
//! - a call that finds the lock taken is counted before it joins the queue,
//!   under the record's mutex, in the same hold in which it tried the lock;
//! - a release reads the counts under the same mutex, and when they are all
//!   zero it lets its locks go before it gives the mutex up.
//!
//! So no call joins a queue between the look that found it empty and the
//! release made in place. A call is uncounted when it has the lock, or when
//! it is dropped while it waits.
//!
//! Lock orders. The record's mutex is taken with no other lock of the realm
//! held and none is taken under it, except that an in-place release drops
//! its tokio guards under it (tokio's own short lock of the queue, which is
//! empty then). It is never held across an await: no function that takes it
//! is async past the point where it gives it up.
//!
//! Only locks taken through the record are counted. A gate of another
//! adapter held with the scopes ([`super::realm::ArmedScopes::hold`]) and a
//! cell locked directly ([`super::realm::SpiRealm::cell`]) are let go as
//! before: in place when no counted lock of the same release has a queue.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard as StdMutexGuard, PoisonError};
use std::task::{Context, Poll};

use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

use super::realm::{ScopeGuard, ScopeId};
use crate::store::release_thread::ReleaseThread;

/// A lock the record counts the queue of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum LockKey {
    /// A scope's cell.
    Scope(ScopeId),
    /// An adapter's gate, by the address of its lock.
    Gate(usize),
}

impl LockKey {
    pub(crate) fn gate(gate: &Arc<RwLock<()>>) -> Self {
        Self::Gate(Arc::as_ptr(gate) as usize)
    }
}

/// How many calls are queued, per lock. A lock with no queue has no entry.
#[derive(Debug, Default)]
struct Queues {
    scopes: HashMap<ScopeId, usize>,
    gates: HashMap<usize, usize>,
}

impl Queues {
    fn join(&mut self, key: &LockKey) {
        match key {
            LockKey::Scope(id) => *self.scopes.entry(id.clone()).or_default() += 1,
            LockKey::Gate(gate) => *self.gates.entry(*gate).or_default() += 1,
        }
    }

    /// Take one call out of `key`'s count; whether other calls are still
    /// queued for it.
    fn leave(&mut self, key: &LockKey) -> bool {
        fn leave_one<K: std::hash::Hash + Eq>(queues: &mut HashMap<K, usize>, key: &K) -> bool {
            match queues.get_mut(key) {
                Some(queued) if *queued > 1 => {
                    *queued -= 1;
                    true
                }
                Some(_) => {
                    queues.remove(key);
                    false
                }
                None => false,
            }
        }
        match key {
            LockKey::Scope(id) => leave_one(&mut self.scopes, id),
            LockKey::Gate(gate) => leave_one(&mut self.gates, gate),
        }
    }

    fn any(&self) -> bool {
        !(self.scopes.is_empty() && self.gates.is_empty())
    }

    fn has_gate(&self, gate: &Arc<RwLock<()>>) -> bool {
        self.gates.contains_key(&(Arc::as_ptr(gate) as usize))
    }
}

/// The realm's hand-over record. See the module documentation.
#[derive(Debug, Default)]
pub(crate) struct HandoffRecord {
    queues: StdMutex<Queues>,
}

impl HandoffRecord {
    fn queues(&self) -> StdMutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take a lock with `try_now` when it is free. Otherwise count this call
    /// as queued for `key`: the answer waits in the lock's queue
    /// ([`Queued::wait`]).
    pub(crate) fn try_or_queue<G>(
        &self,
        try_now: impl FnOnce() -> Option<G>,
        key: impl FnOnce() -> LockKey,
    ) -> Result<G, Queued<'_>> {
        let mut queues = self.queues();
        // Tried under the record's mutex: see the module documentation.
        if let Some(guard) = try_now() {
            return Ok(guard);
        }
        let key = key();
        queues.join(&key);
        Err(Queued {
            record: self,
            key: Some(key),
        })
    }

    /// Let go of the scopes and the gate share of one call: in place when no
    /// call is queued for any of them, on the release thread otherwise.
    pub(crate) fn release(&self, guards: Vec<ScopeGuard>, gate: Option<OwnedRwLockReadGuard<()>>) {
        if guards.is_empty() && gate.is_none() {
            return;
        }
        {
            let queues = self.queues();
            let queued = queues.any()
                && (guards
                    .iter()
                    .any(|guard| queues.scopes.contains_key(guard.id()))
                    || gate
                        .as_ref()
                        .is_some_and(|gate| queues.has_gate(OwnedRwLockReadGuard::rwlock(gate))));
            if !queued {
                // Under the record's mutex: no call joins a queue meanwhile.
                drop(guards);
                drop(gate);
                return;
            }
        }
        ReleaseThread::of_process().make_off_worker(Box::new(move || {
            drop(guards);
            drop(gate);
        }));
    }

    /// Let go of a gate held exclusive, as [`Self::release`] does.
    pub(crate) fn release_whole(&self, gate: OwnedRwLockWriteGuard<()>) {
        {
            let queues = self.queues();
            if !queues.has_gate(OwnedRwLockWriteGuard::rwlock(&gate)) {
                drop(gate);
                return;
            }
        }
        ReleaseThread::of_process().make_off_worker(Box::new(move || drop(gate)));
    }

    /// How many calls are queued for `key`.
    #[cfg(test)]
    pub(crate) fn queued_for(&self, key: &LockKey) -> usize {
        let queues = self.queues();
        match key {
            LockKey::Scope(id) => queues.scopes.get(id).copied().unwrap_or(0),
            LockKey::Gate(gate) => queues.gates.get(gate).copied().unwrap_or(0),
        }
    }
}

/// One call counted as queued for a lock, until it is dropped.
#[derive(Debug)]
pub(crate) struct Queued<'a> {
    record: &'a HandoffRecord,
    key: Option<LockKey>,
}

impl<'a> Queued<'a> {
    /// Wait in the lock's queue with `acquire`, the lock's own owned wait.
    pub(crate) fn wait<G: 'static>(
        self,
        acquire: Pin<Box<dyn Future<Output = G> + Send>>,
    ) -> QueuedLock<'a, G> {
        QueuedLock {
            queued: self,
            acquire: Some(acquire),
        }
    }

    /// Take this call out of the count; whether other calls are still
    /// queued for the lock.
    fn leave(&mut self) -> bool {
        match self.key.take() {
            Some(key) => self.record.queues().leave(&key),
            None => false,
        }
    }
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        self.leave();
    }
}

/// A call's wait in a lock's queue.
///
/// Dropped before it has the lock, it leaves the queue on the release thread
/// when other calls are queued behind it: tokio may have assigned the lock
/// to this wait already, and leaving the queue then hands the lock on.
pub(crate) struct QueuedLock<'a, G: 'static> {
    queued: Queued<'a>,
    acquire: Option<Pin<Box<dyn Future<Output = G> + Send>>>,
}

impl<G: 'static> Future for QueuedLock<'_, G> {
    type Output = G;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<G> {
        let this = &mut *self;
        let Some(acquire) = this.acquire.as_mut() else {
            // Polled after it answered: it has nothing more to give.
            return Poll::Pending;
        };
        match acquire.as_mut().poll(cx) {
            Poll::Ready(guard) => {
                this.acquire = None;
                this.queued.leave();
                Poll::Ready(guard)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<G: 'static> Drop for QueuedLock<'_, G> {
    fn drop(&mut self) {
        let others_queued = self.queued.leave();
        if let Some(acquire) = self.acquire.take()
            && others_queued
        {
            ReleaseThread::of_process().make_off_worker(Box::new(move || drop(acquire)));
        }
    }
}
