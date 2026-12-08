//! A call that waits for a scope says who holds it: the scope, the store
//! call that has it, and for how long. The record behind that line names a
//! call only while it holds the scope.

use super::*;
use crate::store::spi::RUNTIME_FAMILY;
use crate::store::spi::handoff::LockKey;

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

// A scope held by a call that gave no name is reported as such, and not
// under the name of a call that held it before.
#[tokio::test(start_paused = true)]
async fn a_call_that_waits_behind_a_call_without_a_name_names_no_earlier_holder() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let runtime_id = LogicalRuntimeId::new("unnamed");
    let scope = ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone());

    // A named call had the scope and let it go.
    drop(
        store
            .locked_for_test(std::slice::from_ref(&scope))
            .await
            .expect("the scope locks"),
    );
    // A call that gives no name has it now.
    let unnamed = realm.lock_scopes(std::slice::from_ref(&scope)).await;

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
            .any(|line| line.contains("rt:unnamed held by a call this store does not name")),
        "no line says that the scope's holder gave no name: {reported:?}"
    );
    assert!(
        !reported.iter().any(|line| line.contains("locked_for_test")),
        "a line names a call that holds the scope no more: {reported:?}"
    );

    drop(unnamed);
    reader.await.unwrap().expect("the read answers");
}

// The record names a scope's holder from the moment a named call has the
// scope until it lets it go, and never a call that only waits for it.
#[tokio::test]
async fn a_scope_names_its_holder_from_the_take_to_the_release() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let scope = ScopeId::new(RUNTIME_FAMILY, "named");
    let cell = realm.cell(&scope);
    let holder = || realm.handoff().holder_of_cell(&cell);
    assert_eq!(holder(), None, "a free scope has no holder");

    // Taken at once.
    let call = store
        .locked_for_test(std::slice::from_ref(&scope))
        .await
        .expect("the scope locks");
    assert_eq!(holder(), Some("locked_for_test"));
    drop(call);
    assert_eq!(holder(), None, "a scope let go names no holder");

    // Taken after a wait in its queue, behind a call that gave no name.
    let unnamed = realm.lock_scopes(std::slice::from_ref(&scope)).await;
    assert_eq!(holder(), None, "a call that gave no name is not recorded");
    let waiting = tokio::spawn({
        let store = Arc::clone(&store);
        let scope = scope.clone();
        async move { store.locked_for_test(std::slice::from_ref(&scope)).await }
    });
    while realm.handoff().queued_for(&LockKey::Scope(scope.clone())) == 0 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        holder(),
        None,
        "a call that waits for a scope does not hold it"
    );
    drop(unnamed);
    let call = waiting
        .await
        .unwrap()
        .expect("the queued call has the scope");
    assert_eq!(holder(), Some("locked_for_test"));
    drop(call);
    assert_eq!(holder(), None, "a scope let go names no holder");
}

// A named call dropped while it waits for a later scope lets go of the
// scopes it had, and the record names it no more.
#[tokio::test]
async fn a_call_dropped_in_the_wait_for_a_later_scope_leaves_no_holder_behind() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let first = ScopeId::new(RUNTIME_FAMILY, "a-first");
    let second = ScopeId::new(RUNTIME_FAMILY, "b-second");
    let first_cell = realm.cell(&first);

    let held = realm.lock_scopes(std::slice::from_ref(&second)).await;
    let waiting = tokio::spawn({
        let store = Arc::clone(&store);
        let ids = [first.clone(), second.clone()];
        async move { store.locked_for_test(&ids).await.map(|_| ()) }
    });
    while realm.handoff().queued_for(&LockKey::Scope(second.clone())) == 0 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        realm.handoff().holder_of_cell(&first_cell),
        Some("locked_for_test"),
        "the call holds its first scope while it waits for its second"
    );

    waiting.abort();
    assert!(
        waiting.await.is_err_and(|ended| ended.is_cancelled()),
        "the waiting call is dropped"
    );
    assert_eq!(
        realm.handoff().holder_of_cell(&first_cell),
        None,
        "a dropped call is still named as the holder of a scope it let go"
    );
    assert_eq!(
        realm.handoff().queued_for(&LockKey::Scope(second.clone())),
        0,
        "a dropped call is still counted in the queue it left"
    );
    drop(held);
}
