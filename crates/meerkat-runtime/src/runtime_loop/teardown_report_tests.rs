//! What the watcher of an exited runtime loop says about a teardown that did
//! not finish within its wait.
//!
//! Two cases reach it. The unregister it joined is still running when the
//! watcher's own wait ends: its coordinator owns it and completes it, and
//! nothing is asked of anyone. Or the teardown ended in an error: the
//! registration stays, detached, until an explicit resume completes its
//! unregister. The first is said below WARN; the second is the warning.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use meerkat_core::types::SessionId;

use super::{
    RuntimeLoopTeardownDisposition, UnfinishedLoopTeardown, report_unfinished_loop_teardown,
};
use crate::RuntimeDriverError;
use crate::identifiers::LogicalRuntimeId;

#[derive(Clone)]
struct SharedBuf(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for SharedBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("log buffer lock")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every line of every level that this thread logs while the guard lives.
fn capture_logs() -> (
    Arc<Mutex<Vec<u8>>>,
    (tracing::subscriber::DefaultGuard, tracing::Dispatch),
) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = |writer_buf: SharedBuf| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer_buf.clone())
            .finish()
    };
    // The anchor and the capture share a subscriber type, with separate
    // buffers: a thread without a subscriber that registers the call site
    // first cannot silence the capture.
    let anchor = tracing::Dispatch::new(subscriber(SharedBuf(Arc::new(Mutex::new(Vec::new())))));
    let guard = tracing::subscriber::set_default(subscriber(SharedBuf(Arc::clone(&buf))));
    (buf, (guard, anchor))
}

fn captured(buf: &Arc<Mutex<Vec<u8>>>) -> String {
    String::from_utf8(buf.lock().expect("log buffer lock").clone()).expect("captured logs are utf8")
}

fn still_in_progress(session_id: &SessionId) -> RuntimeDriverError {
    RuntimeDriverError::UnregisterInProgress {
        runtime_id: LogicalRuntimeId::for_session(session_id),
    }
}

fn failed() -> RuntimeDriverError {
    RuntimeDriverError::Internal("the executor's cleanup after the stop failed".to_string())
}

#[test]
fn only_an_unregister_still_in_progress_is_not_a_detached_registration() {
    let session_id = SessionId::new();
    assert_eq!(
        UnfinishedLoopTeardown::of(&still_in_progress(&session_id)),
        UnfinishedLoopTeardown::UnregisterInFlight,
        "the watcher's wait ended; the unregister it joined runs on"
    );
    for error in [
        failed(),
        RuntimeDriverError::RecoveryRepairBlocked {
            evidence_digest: None,
            reason: "the runtime must reload".to_string(),
        },
        RuntimeDriverError::RuntimeStopInProgress {
            runtime_id: LogicalRuntimeId::for_session(&session_id),
        },
        RuntimeDriverError::NotReady {
            state: crate::RuntimeState::Destroyed,
        },
    ] {
        assert_eq!(
            UnfinishedLoopTeardown::of(&error),
            UnfinishedLoopTeardown::Detached,
            "every other error leaves the registration to an explicit resume: {error}"
        );
    }
}

#[test]
fn an_unregister_still_in_progress_is_said_below_warn_and_asks_for_no_resume() {
    let session_id = SessionId::new();
    let (buf, _capture) = capture_logs();

    let said = report_unfinished_loop_teardown(
        &session_id,
        RuntimeLoopTeardownDisposition::PreserveRegistration,
        &still_in_progress(&session_id),
    );

    let logged = captured(&buf);
    assert_eq!(said, UnfinishedLoopTeardown::UnregisterInFlight);
    assert_eq!(logged.lines().count(), 1, "one line is said: {logged}");
    assert!(logged.contains(" INFO "), "{logged}");
    assert!(!logged.contains(" WARN "), "{logged}");
    assert!(
        logged.contains("still in progress") && logged.contains("coordinator"),
        "the line says that the unregister runs on under its coordinator: {logged}"
    );
    assert!(
        !logged.contains("detached until an explicit resume"),
        "nothing waits for a resume: {logged}"
    );
    assert!(logged.contains(&session_id.to_string()), "{logged}");
}

#[test]
fn a_failed_teardown_is_the_warning_that_names_the_detached_registration() {
    let session_id = SessionId::new();
    let (buf, _capture) = capture_logs();

    let said = report_unfinished_loop_teardown(
        &session_id,
        RuntimeLoopTeardownDisposition::UnregisterRequired,
        &failed(),
    );

    let logged = captured(&buf);
    assert_eq!(said, UnfinishedLoopTeardown::Detached);
    assert_eq!(logged.lines().count(), 1, "one line is said: {logged}");
    assert!(logged.contains(" WARN "), "{logged}");
    assert!(
        logged.contains(
            "runtime-loop exit teardown did not complete; the registration is detached \
             until an explicit resume completes its unregister"
        ),
        "{logged}"
    );
    assert!(
        logged.contains("the executor's cleanup after the stop failed"),
        "the warning carries the failure: {logged}"
    );
    assert!(logged.contains(&session_id.to_string()), "{logged}");
}
