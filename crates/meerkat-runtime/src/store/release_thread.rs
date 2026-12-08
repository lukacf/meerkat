//! A thread that lets store locks go.
//!
//! tokio hands a lock to the call that queued for it at the moment its
//! holder lets it go, and wakes that call's task where the holder ran. On a
//! worker of a multi-thread runtime the woken task goes to that worker's
//! LIFO slot, which no other worker takes from. A holder that goes on, in
//! the same poll, to a synchronous wait or a long stretch of work keeps the
//! lock's new owner from running for as long.
//!
//! A release made on this thread wakes the queued call from a thread that is
//! no worker of any runtime: its task goes to its runtime's shared queue and
//! the first free worker runs it. The store's locks send a release here
//! whenever a call is queued for what they let go. With nothing queued a
//! release is made in place and is complete when it returns.
//!
//! One thread serves the process. It starts with the first release that
//! needs it and is never joined: it ends with the process. A release that
//! cannot reach it (the thread could not be started, or is gone) is made in
//! place. A release that panics is logged and does not stop the next. A
//! browser build has no thread and makes every release in place.

/// One release: what lets the lock go, or tells the calls that wait.
pub(crate) type Release = Box<dyn FnOnce() + Send + 'static>;

/// The thread, or its absence.
pub(crate) struct ReleaseThread {
    #[cfg(not(target_arch = "wasm32"))]
    releases: Option<std::sync::mpsc::Sender<Release>>,
}

impl ReleaseThread {
    /// The release thread of this process, started by the first call.
    pub(crate) fn of_process() -> &'static Self {
        static THREAD: std::sync::OnceLock<ReleaseThread> = std::sync::OnceLock::new();
        THREAD.get_or_init(Self::start)
    }

    /// Start a release thread. Without one, every release is made in place.
    #[cfg(not(target_arch = "wasm32"))]
    fn start() -> Self {
        let (releases, queued) = std::sync::mpsc::channel::<Release>();
        let started = std::thread::Builder::new()
            .name("meerkat-store-release".to_string())
            .spawn(move || {
                for release in queued {
                    run(release);
                }
            });
        match started {
            Ok(_never_joined) => Self {
                releases: Some(releases),
            },
            Err(error) => {
                tracing::warn!(
                    %error,
                    "the store's release thread could not be started; store locks are let go where their holders run"
                );
                Self { releases: None }
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn start() -> Self {
        Self {}
    }

    /// Make `release` on the thread, or here when the thread cannot be
    /// reached.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn make(&self, release: Release) {
        let Some(releases) = &self.releases else {
            release();
            return;
        };
        if let Err(std::sync::mpsc::SendError(release)) = releases.send(release) {
            release();
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn make(&self, release: Release) {
        release();
    }
}

/// Make one release on the thread. A panic ends that release only.
#[cfg(not(target_arch = "wasm32"))]
fn run(release: Release) {
    if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(release)) {
        let cause = panic
            .downcast_ref::<&'static str>()
            .map(|text| (*text).to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic that carries no text".to_string());
        tracing::error!(%cause, "a store lock release panicked; the release thread goes on");
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::time::Duration;

    const BOUND: Duration = Duration::from_secs(5);

    /// A release that reports the thread it ran on.
    fn reporting(report: std::sync::mpsc::Sender<std::thread::ThreadId>) -> Release {
        Box::new(move || {
            let _ = report.send(std::thread::current().id());
        })
    }

    #[test]
    fn a_release_is_made_on_the_thread_and_not_on_the_caller() {
        let thread = ReleaseThread::start();
        let (report, made_on) = std::sync::mpsc::channel();
        thread.make(reporting(report));
        let made_on = made_on.recv_timeout(BOUND).expect("the release is made");
        assert_ne!(made_on, std::thread::current().id());
    }

    #[test]
    fn a_release_is_made_in_place_when_no_thread_was_started() {
        let thread = ReleaseThread { releases: None };
        let (report, made_on) = std::sync::mpsc::channel();
        thread.make(reporting(report));
        // In place: made before `make` returned.
        assert_eq!(
            made_on.try_recv().expect("the release is made in place"),
            std::thread::current().id()
        );
    }

    #[test]
    fn a_release_is_made_in_place_when_the_thread_is_gone() {
        let (releases, queued) = std::sync::mpsc::channel::<Release>();
        drop(queued);
        let thread = ReleaseThread {
            releases: Some(releases),
        };
        let (report, made_on) = std::sync::mpsc::channel();
        thread.make(reporting(report));
        assert_eq!(
            made_on.try_recv().expect("the release is made in place"),
            std::thread::current().id()
        );
    }

    #[test]
    fn a_release_that_panics_does_not_stop_the_next() {
        let thread = ReleaseThread::start();
        thread.make(Box::new(|| panic!("a release that panics")));
        let (report, made_on) = std::sync::mpsc::channel();
        thread.make(reporting(report));
        let made_on = made_on
            .recv_timeout(BOUND)
            .expect("the release after the panic is made");
        assert_ne!(made_on, std::thread::current().id());
    }

    #[test]
    fn the_process_has_one_release_thread() {
        let (first_report, first) = std::sync::mpsc::channel();
        let (second_report, second) = std::sync::mpsc::channel();
        ReleaseThread::of_process().make(reporting(first_report));
        ReleaseThread::of_process().make(reporting(second_report));
        assert_eq!(
            first.recv_timeout(BOUND).expect("the first release"),
            second.recv_timeout(BOUND).expect("the second release")
        );
    }
}
