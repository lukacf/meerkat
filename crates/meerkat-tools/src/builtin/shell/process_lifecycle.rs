use meerkat_sandbox::ProcessChild;
#[cfg(unix)]
use std::sync::Arc;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;
use tokio::task::JoinHandle;
use tracing::warn;

#[cfg(unix)]
const TERM_GRACE: Duration = Duration::from_secs(2);
#[cfg(unix)]
const GROUP_POLL_INTERVAL: Duration = Duration::from_millis(20);
#[cfg(unix)]
const KILL_SETTLE_TIMEOUT: Duration = Duration::from_millis(500);
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);

/// Ownership guard for the process group created for one shell invocation.
///
/// The group identity is captured before the leader can be reaped because
/// `ProcessChild::id()` becomes unavailable after completion. Keeping the guard armed
/// across every await ensures task cancellation force-kills the complete group.
pub(super) struct OwnedProcessGroup {
    #[cfg(unix)]
    pgid: Option<i32>,
    #[cfg(unix)]
    control: Arc<dyn ProcessGroupControl>,
    #[cfg(unix)]
    term_grace: Duration,
    #[cfg(unix)]
    poll_interval: Duration,
    #[cfg(unix)]
    kill_settle_timeout: Duration,
    #[cfg(unix)]
    kill_already_requested: bool,
    /// A signal of this guard reached a group that still had a member. Kept
    /// when the guard is disarmed: it is a fact about what ended the group's
    /// processes, read after the termination.
    #[cfg(unix)]
    signalled_live_group: bool,
}

impl OwnedProcessGroup {
    pub(super) fn new(child: &ProcessChild) -> Self {
        Self {
            #[cfg(unix)]
            pgid: child.id().map(|pid| pid as i32),
            #[cfg(unix)]
            control: Arc::new(UnixProcessGroupControl),
            #[cfg(unix)]
            term_grace: TERM_GRACE,
            #[cfg(unix)]
            poll_interval: GROUP_POLL_INTERVAL,
            #[cfg(unix)]
            kill_settle_timeout: KILL_SETTLE_TIMEOUT,
            #[cfg(unix)]
            kill_already_requested: false,
            #[cfg(unix)]
            signalled_live_group: false,
        }
    }

    #[cfg(all(unix, test))]
    pub(super) fn with_control(
        child: &ProcessChild,
        control: Arc<dyn ProcessGroupControl>,
        term_grace: Duration,
        kill_settle_timeout: Duration,
    ) -> Self {
        Self {
            pgid: child.id().map(|pid| pid as i32),
            control,
            term_grace,
            poll_interval: Duration::from_millis(1),
            kill_settle_timeout,
            kill_already_requested: false,
            signalled_live_group: false,
        }
    }

    /// Whether a signal of this guard reached a group that still had a
    /// member: the guard, not the command, ended what was still running in
    /// it. A termination first reaps a leader that has exited and asks
    /// whether the group still exists, so a command that ended with every
    /// process it started answers false here, and a group with a member left
    /// answers true once it was signalled. What such a process was writing
    /// then did not end where the process would have ended it. A member that
    /// has exited and is not collected yet still takes the signal, so the
    /// answer can also be true for a command whose processes had all ended:
    /// it errs only towards true.
    ///
    /// Where process groups are not available the answer is false: nothing
    /// is known of a process the command left.
    pub(super) fn signalled_live_group(&self) -> bool {
        #[cfg(unix)]
        {
            self.signalled_live_group
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// TERM the owned group, allow the fixed grace window, then KILL any
    /// survivors. The leader may already have exited; group ownership remains
    /// valid while descendants retain the process-group id.
    #[cfg(unix)]
    pub(super) async fn terminate(&mut self, child: &mut ProcessChild) -> std::io::Result<()> {
        let Some(pgid) = self.pgid else {
            return Ok(());
        };
        // Reap an already-exited leader before probing the group. On macOS an
        // unreaped zombie can make killpg(pgid, 0) report EPERM even when it is
        // the group's final member. Reaping is not itself containment proof:
        // live descendants keep the process group observable and still flow
        // through TERM and KILL below.
        let _ = child.try_wait()?;
        match self.control.exists(pgid) {
            Ok(false) => {
                self.disarm();
                return Ok(());
            }
            Ok(true) => {}
            Err(error)
                if self.kill_already_requested
                    && error.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                // A previously accepted SIGKILL is the containment fence. On
                // macOS, probing that numeric group after its leader exits can
                // return EPERM rather than ESRCH once the identity is no longer
                // signalable as our group. Reap the child and retire the stale
                // identity only with that fence. Reaping the leader alone says
                // nothing about live descendants, so unfenced EPERM remains a
                // hard error and leaves ownership armed.
                let _ = tokio::time::timeout(self.kill_settle_timeout, child.wait()).await;
                self.disarm();
                return Ok(());
            }
            Err(error) => return Err(error),
        }

        if !self.kill_already_requested {
            if !self.control.signal(pgid, ProcessGroupSignal::Term)? {
                self.disarm();
                return Ok(());
            }
            self.signalled_live_group = true;
            let deadline = Instant::now() + self.term_grace;
            while Instant::now() < deadline {
                // Reap the leader as soon as it exits so its zombie does not make
                // an otherwise-empty process group appear live for the full grace.
                let _ = child.try_wait()?;
                if !self.control.exists(pgid)? {
                    self.disarm();
                    return Ok(());
                }
                tokio::time::sleep(self.poll_interval).await;
            }
        }

        // Do this even when the group leader exited during the grace period:
        // descendants can ignore TERM and continue to own inherited pipes.
        if !self.control.signal(pgid, ProcessGroupSignal::Kill)? {
            self.disarm();
            return Ok(());
        }
        self.kill_already_requested = true;
        self.signalled_live_group = true;
        // A successfully dispatched SIGKILL is the containment fence. Waiting
        // for the numeric process-group identity itself to disappear is not:
        // an already-killed orphan/zombie descendant can keep killpg(pgid, 0)
        // observable until an external reaper runs, even though it can no
        // longer execute or emit output. Keep child reaping bounded, then
        // retire the owned identity. Signal-dispatch failure above remains a
        // hard error and leaves the guard armed.
        let _ = tokio::time::timeout(self.kill_settle_timeout, child.wait()).await;
        self.disarm();
        Ok(())
    }

    #[cfg(not(unix))]
    pub(super) async fn terminate(&mut self, child: &mut ProcessChild) -> std::io::Result<()> {
        child.kill().await
    }

    /// Best-effort synchronous fencing for cancellation during an admission
    /// future's drop path, where awaiting graceful acknowledgement is
    /// impossible.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn force_kill_now(&mut self) {
        #[cfg(unix)]
        {
            if let Some(pgid) = self.pgid {
                match self.control.signal(pgid, ProcessGroupSignal::Kill) {
                    Ok(true) => {
                        self.kill_already_requested = true;
                        self.signalled_live_group = true;
                    }
                    Ok(false) => self.disarm(),
                    Err(_) => {}
                }
            }
        }
    }

    pub(super) fn disarm(&mut self) {
        #[cfg(unix)]
        {
            self.pgid = None;
            self.kill_already_requested = false;
        }
    }
}

#[cfg(unix)]
#[derive(Clone, Copy)]
pub(super) enum ProcessGroupSignal {
    Term,
    Kill,
}

#[cfg(unix)]
pub(super) trait ProcessGroupControl: Send + Sync {
    /// Returns false only when the kernel proves the group no longer exists.
    fn signal(&self, pgid: i32, signal: ProcessGroupSignal) -> std::io::Result<bool>;
    fn exists(&self, pgid: i32) -> std::io::Result<bool>;
}

#[cfg(unix)]
struct UnixProcessGroupControl;

#[cfg(unix)]
impl ProcessGroupControl for UnixProcessGroupControl {
    fn signal(&self, pgid: i32, signal: ProcessGroupSignal) -> std::io::Result<bool> {
        use nix::errno::Errno;
        use nix::sys::signal::{Signal, killpg};
        use nix::unistd::Pid;

        let signal = match signal {
            ProcessGroupSignal::Term => Signal::SIGTERM,
            ProcessGroupSignal::Kill => Signal::SIGKILL,
        };
        match killpg(Pid::from_raw(pgid), signal) {
            Ok(()) => Ok(true),
            Err(Errno::ESRCH) => Ok(false),
            Err(error) => Err(std::io::Error::from_raw_os_error(error as i32)),
        }
    }

    fn exists(&self, pgid: i32) -> std::io::Result<bool> {
        process_group_exists(pgid)
    }
}

#[cfg(unix)]
fn process_group_exists(pgid: i32) -> std::io::Result<bool> {
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::Pid;

    match kill(Pid::from_raw(-pgid), None) {
        Ok(()) => Ok(true),
        Err(Errno::ESRCH) => Ok(false),
        Err(error) => Err(std::io::Error::from_raw_os_error(error as i32)),
    }
}

#[cfg(unix)]
impl Drop for OwnedProcessGroup {
    fn drop(&mut self) {
        if let Some(pgid) = self.pgid.take() {
            let _ = self.control.signal(pgid, ProcessGroupSignal::Kill);
        }
    }
}

/// Drain a reader task without allowing a leaked/escaped writer to hold the
/// shell waiter forever.
pub(super) async fn join_output_bounded<T: Default>(
    mut handle: JoinHandle<std::io::Result<T>>,
    label: &str,
) -> T {
    match tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, &mut handle).await {
        Ok(Ok(Ok(buf))) => buf,
        Ok(Ok(Err(error))) => {
            warn!("Failed to read {}: {}", label, error);
            T::default()
        }
        Ok(Err(error)) => {
            warn!("{} reader task failed: {}", label, error);
            T::default()
        }
        Err(_) => {
            handle.abort();
            let _ = handle.await;
            warn!("{} reader task exceeded bounded drain timeout", label);
            T::default()
        }
    }
}

/// Join a reader that projects directly onto a channel without allowing an
/// escaped writer to retain that reader task forever.
pub(super) async fn join_reader_bounded(mut handle: JoinHandle<()>, label: &str) {
    match tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, &mut handle).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            warn!("{} reader task failed: {}", label, error);
        }
        Err(_) => {
            handle.abort();
            let _ = handle.await;
            warn!("{} reader task exceeded bounded drain timeout", label);
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::process::Command;

    struct FailingControl {
        fail_probe: bool,
        fail_signal: bool,
        always_exists: bool,
        signals: AtomicUsize,
    }

    struct PermissionDeniedAfterKillFenceControl {
        signals: AtomicUsize,
    }

    #[cfg(target_os = "macos")]
    struct LeaderReapObservingControl {
        leader_pid: i32,
        observed_absent: AtomicBool,
        signals: AtomicUsize,
    }

    #[cfg(target_os = "macos")]
    impl ProcessGroupControl for LeaderReapObservingControl {
        fn signal(&self, _pgid: i32, _signal: ProcessGroupSignal) -> std::io::Result<bool> {
            self.signals.fetch_add(1, Ordering::SeqCst);
            Err(std::io::Error::other(
                "an absent single-member group must not be signalled",
            ))
        }

        fn exists(&self, _pgid: i32) -> std::io::Result<bool> {
            use nix::errno::Errno;
            use nix::sys::signal::kill;
            use nix::unistd::Pid;

            match kill(Pid::from_raw(self.leader_pid), None) {
                Err(Errno::ESRCH) => {
                    self.observed_absent.store(true, Ordering::SeqCst);
                    Ok(false)
                }
                Ok(()) => Err(std::io::Error::other(
                    "group probe ran before the exited leader was reaped",
                )),
                Err(error) => Err(std::io::Error::from_raw_os_error(error as i32)),
            }
        }
    }

    impl ProcessGroupControl for PermissionDeniedAfterKillFenceControl {
        fn signal(&self, _pgid: i32, _signal: ProcessGroupSignal) -> std::io::Result<bool> {
            self.signals.fetch_add(1, Ordering::SeqCst);
            Ok(true)
        }

        fn exists(&self, _pgid: i32) -> std::io::Result<bool> {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "stale process-group identity",
            ))
        }
    }

    impl ProcessGroupControl for FailingControl {
        fn signal(&self, _pgid: i32, _signal: ProcessGroupSignal) -> std::io::Result<bool> {
            self.signals.fetch_add(1, Ordering::SeqCst);
            if self.fail_signal {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected signal failure",
                ))
            } else {
                Ok(true)
            }
        }

        fn exists(&self, _pgid: i32) -> std::io::Result<bool> {
            if self.fail_probe {
                Err(std::io::Error::other("injected probe failure"))
            } else {
                Ok(self.always_exists)
            }
        }
    }

    async fn short_lived_child() -> ProcessChild {
        Command::new("/usr/bin/true")
            .spawn()
            .expect("spawn short-lived child")
            .into()
    }

    #[cfg(target_os = "macos")]
    async fn wait_until_zombie(pid: i32) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let output = Command::new("/bin/ps")
                    .args(["-o", "state=", "-p"])
                    .arg(pid.to_string())
                    .output()
                    .await
                    .expect("inspect short-lived child state");
                if String::from_utf8_lossy(&output.stdout)
                    .trim()
                    .starts_with('Z')
                {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("short-lived child must become an unreaped zombie");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn terminate_reaps_exited_leader_before_group_probe() {
        let mut child: ProcessChild = Command::new("/usr/bin/true")
            .spawn()
            .expect("spawn short-lived child")
            .into();
        let leader_pid = child.id().expect("child pid") as i32;
        wait_until_zombie(leader_pid).await;
        let control = Arc::new(LeaderReapObservingControl {
            leader_pid,
            observed_absent: AtomicBool::new(false),
            signals: AtomicUsize::new(0),
        });
        let mut group = OwnedProcessGroup::with_control(
            &child,
            control.clone(),
            Duration::ZERO,
            Duration::ZERO,
        );

        group
            .terminate(&mut child)
            .await
            .expect("exited leader must be reaped before group probing");

        assert!(control.observed_absent.load(Ordering::SeqCst));
        assert_eq!(control.signals.load(Ordering::SeqCst), 0);
        assert!(group.pgid.is_none());
    }

    #[tokio::test]
    async fn a_termination_says_whether_it_signalled_a_group_with_a_member_left() {
        // The group is gone once the leader is reaped: nothing is signalled.
        let mut child = short_lived_child().await;
        let control = Arc::new(FailingControl {
            fail_probe: false,
            fail_signal: false,
            always_exists: false,
            signals: AtomicUsize::new(0),
        });
        let mut group = OwnedProcessGroup::with_control(
            &child,
            control.clone(),
            Duration::ZERO,
            Duration::ZERO,
        );
        assert!(!group.signalled_live_group());
        group
            .terminate(&mut child)
            .await
            .expect("the group is gone");
        assert_eq!(control.signals.load(Ordering::SeqCst), 0);
        assert!(
            !group.signalled_live_group(),
            "a command that ended with every process it started was not ended by the guard"
        );

        // The group still has a member: it is signalled, and the fact stays
        // readable after the guard is disarmed.
        let mut child = short_lived_child().await;
        let control = Arc::new(FailingControl {
            fail_probe: false,
            fail_signal: false,
            always_exists: true,
            signals: AtomicUsize::new(0),
        });
        let mut group = OwnedProcessGroup::with_control(
            &child,
            control.clone(),
            Duration::ZERO,
            Duration::ZERO,
        );
        group
            .terminate(&mut child)
            .await
            .expect("the group is signalled");
        assert!(control.signals.load(Ordering::SeqCst) > 0);
        assert!(group.pgid.is_none(), "the guard is disarmed");
        assert!(
            group.signalled_live_group(),
            "a group with a member left was ended by the guard"
        );
    }

    #[tokio::test]
    async fn terminate_stays_armed_when_group_probe_fails() {
        let mut child = short_lived_child().await;
        let control = Arc::new(FailingControl {
            fail_probe: true,
            fail_signal: false,
            always_exists: true,
            signals: AtomicUsize::new(0),
        });
        let mut group =
            OwnedProcessGroup::with_control(&child, control, Duration::ZERO, Duration::ZERO);

        assert!(group.terminate(&mut child).await.is_err());
        assert!(
            group.pgid.is_some(),
            "probe failure must leave the guard armed"
        );
    }

    #[tokio::test]
    async fn terminate_stays_armed_when_group_signal_fails() {
        let mut child = short_lived_child().await;
        let control = Arc::new(FailingControl {
            fail_probe: false,
            fail_signal: true,
            always_exists: true,
            signals: AtomicUsize::new(0),
        });
        let mut group =
            OwnedProcessGroup::with_control(&child, control, Duration::ZERO, Duration::ZERO);

        assert!(group.terminate(&mut child).await.is_err());
        assert!(
            group.pgid.is_some(),
            "signal failure must leave the guard armed"
        );
    }

    #[tokio::test]
    async fn accepted_drop_kill_fence_allows_stale_permission_denied_identity_to_retire() {
        let mut child = short_lived_child().await;
        let control = Arc::new(PermissionDeniedAfterKillFenceControl {
            signals: AtomicUsize::new(0),
        });
        let mut group = OwnedProcessGroup::with_control(
            &child,
            control.clone(),
            Duration::ZERO,
            Duration::ZERO,
        );

        group.force_kill_now();
        group
            .terminate(&mut child)
            .await
            .expect("accepted kill fence must retire a stale unsignalable group identity");

        assert!(group.pgid.is_none());
        assert_eq!(
            control.signals.load(Ordering::SeqCst),
            1,
            "the accepted drop-time kill is the required ordering witness"
        );
    }

    #[tokio::test]
    async fn reaped_leader_does_not_authorize_unfenced_permission_denied_retirement() {
        let mut child = short_lived_child().await;
        let control = Arc::new(PermissionDeniedAfterKillFenceControl {
            signals: AtomicUsize::new(0),
        });
        let mut group = OwnedProcessGroup::with_control(
            &child,
            control.clone(),
            Duration::ZERO,
            Duration::ZERO,
        );
        child.wait().await.expect("reap short-lived leader");

        let error = group
            .terminate(&mut child)
            .await
            .expect_err("reaped leader cannot prove descendant containment");

        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(
            group.pgid.is_some(),
            "unfenced EPERM must keep process-group ownership armed"
        );
        assert!(
            !group.kill_already_requested,
            "the guard must not invent a kill fence from leader reaping"
        );
        assert_eq!(
            control.signals.load(Ordering::SeqCst),
            0,
            "the EPERM probe happened before any accepted TERM or KILL"
        );
        group.disarm();
    }

    #[tokio::test]
    async fn accepted_kill_fence_retires_observable_zombie_group_identity() {
        let mut child = short_lived_child().await;
        let control = Arc::new(FailingControl {
            fail_probe: false,
            fail_signal: false,
            always_exists: true,
            signals: AtomicUsize::new(0),
        });
        let mut group = OwnedProcessGroup::with_control(
            &child,
            control.clone(),
            Duration::ZERO,
            Duration::ZERO,
        );

        group
            .terminate(&mut child)
            .await
            .expect("accepted SIGKILL is the bounded containment fence");
        assert!(
            group.pgid.is_none(),
            "an observable zombie identity must not wedge containment"
        );
        assert!(
            control.signals.load(Ordering::SeqCst) >= 2,
            "TERM and KILL must both be attempted"
        );
    }
}
