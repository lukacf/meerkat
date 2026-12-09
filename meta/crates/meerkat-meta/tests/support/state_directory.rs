//! Explicit cleanup for a test's exclusively owned persistent state.
#![allow(clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::time::Duration;

/// A persistent fixture removes its state only through an explicit, checked
/// close. A failed assertion or unfinished shutdown leaves its evidence intact.
pub fn new_state_directory() -> std::io::Result<tempfile::TempDir> {
    let mut directory = tempfile::tempdir_in(std::env::current_dir()?)?;
    directory.disable_cleanup(true);
    Ok(directory)
}

/// A weak witness that the runtime and its Console views released their store.
#[must_use = "observe release after dropping the test's runtime and router owners"]
pub struct RuntimeRelease {
    store: std::sync::Weak<dyn meerkat_meta::console_aggregator::ConsoleLogStore>,
    wait: Duration,
}

impl RuntimeRelease {
    /// Projection tasks may finish after shutdown returns. Observe their
    /// shared store's release within the fixture's existing guard, after
    /// dropping its explicit owners. This is not a SQLite ownership fence:
    /// the directory still needs its one-shot observer drain afterward.
    pub async fn wait(self) {
        tokio::time::timeout(self.wait, async {
            while self.store.strong_count() != 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("test runtime and console tasks release their store within the fixture guard");
    }
}

/// Stop is only a pause. Finish the composition and observe its actor returning,
/// then hand the caller a witness to await after dropping its explicit owners.
pub async fn shutdown_runtime(
    runtime: &meerkat_meta::UnifiedRuntime,
    wait: Duration,
) -> RuntimeRelease {
    let store = runtime.console_log_store();
    let released = RuntimeRelease {
        store: std::sync::Arc::downgrade(&store),
        wait,
    };
    // The witness must not keep its own strong owner through teardown.
    drop(store);
    let mut actor = runtime.mob_handle().actor_task_watch();
    let report = runtime.shutdown().await;
    assert!(
        report.cleanup_completed(),
        "test runtime did not shut down: {report:?}"
    );
    let terminal_clean = match &report.mob_terminal_shutdown {
        meerkat_meta::unified_runtime::MobTerminalShutdownOutcome::Completed(terminal) => {
            terminal.is_clean()
        }
        meerkat_meta::unified_runtime::MobTerminalShutdownOutcome::AlreadyShutDown => true,
        _ => false,
    };
    assert!(
        terminal_clean,
        "test mob retained teardown work: {report:?}"
    );
    assert_eq!(
        tokio::time::timeout(wait, actor.wait())
            .await
            .expect("test mob actor exits within the fixture guard"),
        meerkat_mob::MobActorTaskWait::Returned,
        "test mob actor did not return"
    );
    released
}

/// Call only after finishing runtime work and dropping every router, runtime
/// and store clone. This observer fence does not cover other processes, later
/// openers, or path-only operations: the test must own that isolation.
///
/// Refusal returns the preserved directory and its diagnostic. Ordinary callers
/// fail immediately rather than polling for an owner to disappear. Recursive
/// removal before this fence races WAL/SHM creation.
pub async fn close_state_directory(
    mut directory: tempfile::TempDir,
    mob_databases: impl IntoIterator<Item = PathBuf>,
    wait: Duration,
) -> Result<(), (tempfile::TempDir, String)> {
    directory.disable_cleanup(true);
    for database in mob_databases {
        let path = database.clone();
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        // drain_observers is deliberately blocking and unbounded. A Tokio
        // blocking task would keep the test runtime's Drop waiting after our
        // watchdog fired. This test-owned thread is joined on success; on a
        // timeout its directory stays intact and the test reports failure.
        let worker = match std::thread::Builder::new()
            .name("test-mob-observer-drain".to_string())
            .spawn(move || {
                let result = meerkat_mob::SqliteMobStores::drain_observers(path);
                let _ = result_tx.send(result);
            }) {
            Ok(worker) => worker,
            Err(error) => {
                return Err((
                    directory,
                    format!("could not start observer drain: {error}"),
                ));
            }
        };
        let observed = tokio::time::timeout(wait, result_rx).await;
        if observed.is_err() {
            return Err((
                directory,
                format!(
                    "observer drain of {} exceeded the fixture guard; its thread may still be running",
                    database.display()
                ),
            ));
        }
        let joined = worker.join().is_ok();
        let settled = match &observed {
            Ok(Ok(Ok(meerkat_mob::SqliteMobObserverDrain::NotFound))) => joined,
            Ok(Ok(Ok(meerkat_mob::SqliteMobObserverDrain::Closed(report)))) => {
                joined
                    && report.catch_up_settled
                    && report.unjoined_workers == 0
                    && report.joining_elsewhere == 0
                    && report.panicked_workers == 0
                    && !report.replacement_registered
            }
            _ => false,
        };
        if !settled {
            return Err((
                directory,
                format!(
                    "the observer of {} did not settle: {observed:?}",
                    database.display()
                ),
            ));
        }
    }
    let path = directory.path().to_owned();
    if let Err(error) = directory.close() {
        panic!("test state {} did not close: {error}", path.display());
    }
    assert!(
        !path.exists(),
        "closed test state still exists: {}",
        path.display()
    );
    Ok(())
}

#[allow(
    dead_code,
    reason = "shared with fixtures that use only an ephemeral state directory"
)]
pub async fn close_mob_state(directory: tempfile::TempDir, wait: Duration) {
    let database = directory.path().join("event_log.sqlite3");
    close_state_directory(directory, [database], wait)
        .await
        .expect("test state retained because its observer did not settle");
}
