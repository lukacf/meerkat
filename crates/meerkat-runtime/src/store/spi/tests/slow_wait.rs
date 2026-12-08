//! A call that waits for a scope says who holds it: the scope, the store
//! call that has it, and for how long.

use super::*;

/// A writer that keeps what a subscriber prints.
#[derive(Clone)]
struct Lines(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("the captured lines")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Capture this thread's log lines, without their times.
fn capture() -> (Lines, tracing::subscriber::DefaultGuard) {
    let lines = Lines(Arc::new(std::sync::Mutex::new(Vec::new())));
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .without_time()
        .with_writer(move || writer.clone())
        .finish();
    (lines, tracing::subscriber::set_default(subscriber))
}

/// The captured lines that report an await as still pending.
fn still_pending(lines: &Lines) -> Vec<String> {
    String::from_utf8(lines.0.lock().expect("the captured lines").clone())
        .expect("captured lines are utf8")
        .lines()
        .filter(|line| line.contains("watched await is still pending"))
        .map(str::to_owned)
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_call_that_waits_for_a_scope_names_the_call_that_holds_it() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let store = Arc::new(store);
    let runtime_id = LogicalRuntimeId::new("held");

    // A write of the runtime whose commit the host holds open: it has the
    // runtime's scope until that commit settles.
    let held_open = Arc::new(tokio::sync::Notify::new());
    *host.commit_gate.lock().unwrap() = Some(Arc::clone(&held_open));
    let started = host.commits_started.load(Ordering::Acquire);
    let writer = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        tokio::spawn(async move {
            store
                .persist_input_state(
                    &runtime_id,
                    &persistable(StoredInputState::new_accepted(InputId::new())),
                )
                .await
        })
    };
    while host.commits_started.load(Ordering::Acquire) == started {
        tokio::task::yield_now().await;
    }

    // A read of the same runtime waits for the scope, past the point at
    // which a watched await is reported.
    let reader = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        tokio::spawn(async move { store.load_input_states(&runtime_id).await })
    };
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;

    let reported = still_pending(&lines);
    assert!(
        reported
            .iter()
            .any(|line| line.contains("rt:held") && line.contains("persist_input_state")),
        "no line names the scope and the store call that holds it: {reported:?}"
    );

    *host.commit_gate.lock().unwrap() = None;
    held_open.notify_one();
    writer.await.unwrap().expect("the held write lands");
    reader.await.unwrap().expect("the read answers");
}
