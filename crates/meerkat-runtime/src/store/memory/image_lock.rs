//! The lock of the in-memory image.
//!
//! Every call of the in-memory store works on one image, a step at a time,
//! and no step awaits. A std mutex holds the image for a step. Nothing is
//! handed over when a step ends: the next step is made by whichever thread
//! takes the mutex next, so the image never has an owner that is not
//! running. (A tokio mutex hands itself to the call that queued first, and
//! that call's task may sit behind a worker that waits: see
//! [`crate::store::release_thread`].)
//!
//! A controller custody keeps every call out for longer than a step. It is
//! a state of the lock and not a held guard: a call that meets it waits to
//! be told that it ended, and then takes the image like any other. Every
//! waiting call is told, since none of them is handed the image and so none
//! can be relied on to tell the next. They are told from the store's release
//! thread: a call told by a runtime worker would wait for that worker's next
//! poll.
//!
//! The guard of a step is not `Send`. A step that awaited while it held the
//! image would make its call's future not `Send`, and the store's calls must
//! be: the compiler refuses such a step.
//!
//! A call's wait for the end of a custody is a watched await: when it lasts
//! it is reported, with how long the custody has held the image. The line
//! that ends a reported wait names the image alone. A browser build writes
//! none of these lines: the watched await keeps no timer there.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard as StdMutexGuard, PoisonError, TryLockError};

use meerkat_core::time_compat::Instant;

use crate::store::release_thread::ReleaseThread;
use crate::tokio::sync::Notify;

/// The step a call's wait for the end of a custody is reported as when it
/// lasts ([`meerkat_core::slow_await::warn_if_slow`]).
const CUSTODY_WAIT_STEP: &str = "runtime store: wait for the end of a controller custody";

/// The image, and what the lock knows of a custody.
struct Slot<T> {
    /// A custody holds the image, since then: no step starts.
    custody: Option<Instant>,
    /// How many calls wait to be told that the custody ended. Counted under
    /// the slot's mutex, so the custody's end reads it exactly.
    waiting: usize,
    /// Test support: how many more steps may start. `None`: every step.
    #[cfg(test)]
    steps_left_for_test: Option<usize>,
    image: T,
}

pub(crate) struct ImageLock<T> {
    slot: StdMutex<Slot<T>>,
    custody_ended: Arc<Notify>,
}

impl<T> std::fmt::Debug for ImageLock<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageLock").finish_non_exhaustive()
    }
}

impl<T> ImageLock<T> {
    pub(crate) fn new(image: T) -> Self {
        Self {
            slot: StdMutex::new(Slot {
                custody: None,
                waiting: 0,
                #[cfg(test)]
                steps_left_for_test: None,
                image,
            }),
            custody_ended: Arc::new(Notify::new()),
        }
    }

    fn slot(&self) -> StdMutexGuard<'_, Slot<T>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take the image for one step. Waits only while a custody holds it.
    pub(crate) async fn lock(&self) -> ImageGuard<'_, T> {
        let mut call = WaitingCall::new(self);
        // Most calls meet no custody and listen for nothing.
        if let Some(slot) = call.look() {
            return ImageGuard { slot };
        }
        loop {
            let mut ended = Box::pin(self.custody_ended.notified());
            // Listening before the look: a custody that ends between the
            // look and the wait still tells this call.
            ended.as_mut().enable();
            if let Some(slot) = call.look() {
                return ImageGuard { slot };
            }
            let wait = CustodyWait::new(call.custody_since);
            meerkat_core::slow_await::warn_if_slow(
                &wait,
                CUSTODY_WAIT_STEP,
                Box::pin(async {
                    ended.await;
                    wait.finish();
                }),
            )
            .await;
        }
    }

    /// Start a custody of the image, refused while a step or another
    /// custody has it.
    pub(crate) fn try_custody(&self) -> Option<ImageCustody<'_, T>> {
        let mut slot = match self.slot.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        if slot.custody.is_some() {
            return None;
        }
        slot.custody = Some(Instant::now());
        Some(ImageCustody { lock: self })
    }

    /// Start a custody of the image, after any custody that holds it.
    #[cfg(test)]
    pub(crate) async fn custody(&self) -> ImageCustody<'_, T> {
        let mut call = WaitingCall::new(self);
        loop {
            let ended = self.custody_ended.notified();
            let mut ended = std::pin::pin!(ended);
            ended.as_mut().enable();
            if let Some(mut slot) = call.look() {
                slot.custody = Some(Instant::now());
                return ImageCustody { lock: self };
            }
            ended.await;
        }
    }

    /// Whether a custody holds the image now.
    #[cfg(test)]
    pub(crate) fn in_custody(&self) -> bool {
        self.slot().custody.is_some()
    }

    /// Whether a step has the image now.
    #[cfg(test)]
    pub(crate) fn in_step(&self) -> bool {
        matches!(self.slot.try_lock(), Err(TryLockError::WouldBlock))
    }

    /// Let `steps` more steps start and make every later one wait, as a
    /// custody would. Test support for rows that interleave calls a step at
    /// a time; [`Self::allow_every_step_for_test`] ends it.
    #[cfg(test)]
    pub(crate) fn allow_steps_for_test(&self, steps: usize) {
        self.slot().steps_left_for_test = Some(steps);
        self.custody_ended.notify_waiters();
    }

    #[cfg(test)]
    pub(crate) fn allow_every_step_for_test(&self) {
        self.slot().steps_left_for_test = None;
        self.custody_ended.notify_waiters();
    }
}

/// A call on its way to the image, counted among the waiting ones while a
/// custody keeps it out.
struct WaitingCall<'a, T> {
    lock: &'a ImageLock<T>,
    counted: bool,
    /// Since when the custody that kept this call out at its last look has
    /// held the image.
    custody_since: Option<Instant>,
}

impl<'a, T> WaitingCall<'a, T> {
    fn new(lock: &'a ImageLock<T>) -> Self {
        Self {
            lock,
            counted: false,
            custody_since: None,
        }
    }

    /// The image when no custody holds it. Otherwise the call is counted as
    /// waiting, until its next look or its drop.
    fn look(&mut self) -> Option<StdMutexGuard<'a, Slot<T>>> {
        let mut slot = self.lock.slot();
        if self.counted {
            slot.waiting = slot.waiting.saturating_sub(1);
            self.counted = false;
        }
        self.custody_since = slot.custody;
        if slot.custody.is_some() {
            slot.waiting += 1;
            self.counted = true;
            return None;
        }
        #[cfg(test)]
        match slot.steps_left_for_test.as_mut() {
            Some(0) => {
                slot.waiting += 1;
                self.counted = true;
                return None;
            }
            Some(left) => *left -= 1,
            None => {}
        }
        Some(slot)
    }
}

impl<T> Drop for WaitingCall<'_, T> {
    fn drop(&mut self) {
        // Counted only while this call does not hold the slot's mutex.
        if self.counted {
            let mut slot = self.lock.slot();
            slot.waiting = slot.waiting.saturating_sub(1);
        }
    }
}

/// A call's wait for the end of a custody, as a line about it names it: the
/// image, and for how long the custody has held it. Once the wait is over
/// ([`Self::finish`]) it is the image alone: the custody has ended.
struct CustodyWait {
    since: Option<Instant>,
    ended: AtomicBool,
}

impl CustodyWait {
    fn new(since: Option<Instant>) -> Self {
        Self {
            since,
            ended: AtomicBool::new(false),
        }
    }

    /// The wait is over: the call was told that the custody ended. Set by
    /// the wait's own future, in the poll in which the line that ends the
    /// wait is written.
    fn finish(&self) {
        self.ended.store(true, Ordering::Relaxed);
    }
}

impl std::fmt::Display for CustodyWait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.since {
            Some(since) if !self.ended.load(Ordering::Relaxed) => write!(
                f,
                "the in-memory image, in a controller custody for {} ms",
                since.elapsed().as_millis()
            ),
            _ => f.write_str("the in-memory image"),
        }
    }
}

/// The image, for one step.
pub(crate) struct ImageGuard<'a, T> {
    slot: StdMutexGuard<'a, Slot<T>>,
}

impl<T> std::ops::Deref for ImageGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.slot.image
    }
}

impl<T> std::ops::DerefMut for ImageGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.slot.image
    }
}

/// A custody of the image: no step starts until it is dropped.
pub(crate) struct ImageCustody<'a, T> {
    lock: &'a ImageLock<T>,
}

impl<T> ImageCustody<'_, T> {
    /// Read the image under the custody.
    pub(crate) fn read<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        read(&self.lock.slot().image)
    }
}

impl<T> Drop for ImageCustody<'_, T> {
    fn drop(&mut self) {
        let waiting = {
            let mut slot = self.lock.slot();
            slot.custody = None;
            slot.waiting
        };
        // A call counted as waiting listens already, or looks again before
        // it does and finds the custody gone. With none counted, none is
        // left to tell.
        if waiting > 0 {
            let ended = Arc::clone(&self.lock.custody_ended);
            ReleaseThread::of_process().make_off_worker(Box::new(move || ended.notify_waiters()));
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_step_takes_the_image_and_the_next_step_sees_its_change() {
        let lock = ImageLock::new(1_u32);
        *lock.lock().await += 1;
        assert_eq!(*lock.lock().await, 2);
    }

    #[tokio::test]
    async fn a_custody_is_refused_while_a_step_or_a_custody_has_the_image() {
        let lock = ImageLock::new(());
        let step = lock.lock().await;
        assert!(lock.try_custody().is_none(), "a step has the image");
        drop(step);
        let custody = lock.try_custody().expect("the image is free");
        assert!(lock.try_custody().is_none(), "a custody has the image");
        drop(custody);
        assert!(lock.try_custody().is_some());
    }

    #[tokio::test]
    async fn a_custody_reads_the_image_and_keeps_steps_out_until_it_ends() {
        let lock = Arc::new(ImageLock::new(7_u32));
        let custody = lock.try_custody().expect("the custody");
        assert_eq!(custody.read(|image| *image), 7);
        let step = tokio::spawn({
            let lock = Arc::clone(&lock);
            async move { *lock.lock().await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!step.is_finished(), "the step waits for the custody");
        drop(custody);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), step)
                .await
                .expect("the step is told that the custody ended")
                .expect("the step's task"),
            7
        );
    }

    #[tokio::test]
    async fn a_call_dropped_while_it_waits_for_a_custody_is_no_longer_counted() {
        let lock = Arc::new(ImageLock::new(()));
        let custody = lock.try_custody().expect("the custody");
        let waiting = tokio::spawn({
            let lock = Arc::clone(&lock);
            async move {
                let _step = lock.lock().await;
            }
        });
        while lock.slot().waiting == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        waiting.abort();
        let _ = waiting.await;
        assert_eq!(lock.slot().waiting, 0);
        drop(custody);
        assert!(!lock.in_custody());
    }
}
