//! A call that waits for a scope says who holds it: the scope, the store
//! call that has it, and for how long. The record behind that line names a
//! call only while it holds the scope. A call that waits for the store's
//! gate, or for the end of a controller custody of the in-memory image,
//! says what it waits behind in the same way.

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

// A call that waits for a share of the store's gate behind a cross-scope
// read says which read is queued for the gate whole, and that read says
// which call inside the gate has held a scope longest.
#[tokio::test(start_paused = true)]
async fn calls_that_wait_at_the_gate_name_the_read_queued_for_it_and_the_call_inside() {
    let (lines, _capturing) = capture();
    // A host whose declared longest commit is well past the point at which
    // a watched await is reported: a cross-scope read stays in the gate's
    // queue for that long before it steps out.
    let timing = FenceTiming::try_new(Duration::from_secs(10), Duration::from_secs(30))
        .and_then(|timing| timing.try_with_max_commit_latency(Duration::from_secs(10)))
        .unwrap();
    let host = Arc::new(TestHost::with_timing(timing));
    let (realm, store) = open(&host).await;
    assert!(
        realm.timing().max_commit_latency() > meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER * 2,
        "the row needs a read that stays queued past the point of the first line"
    );
    let store = Arc::new(store);
    let healthy = LogicalRuntimeId::new("healthy");
    store
        .persist_input_state(
            &healthy,
            &persistable(StoredInputState::new_accepted(InputId::new())),
        )
        .await
        .expect("the healthy runtime lands");

    // A call that stays inside: it holds a share of the gate and a scope.
    let inside = store
        .locked_for_test(&[ScopeId::new(RUNTIME_FAMILY, "stays-inside")])
        .await
        .expect("the call's locks");
    // A cross-scope read queues for the gate whole behind it.
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.list_runtime_delivery_authorities().await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !listing.is_finished(),
        "the listing waits for the call inside"
    );
    // A read of another runtime queues for a share behind the read.
    let reader = {
        let store = Arc::clone(&store);
        let healthy = healthy.clone();
        tokio::spawn(async move { store.load_input_states(&healthy).await })
    };
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;

    let reported = still_pending(&lines);
    assert!(
        reported.iter().any(|line| {
            line.contains("host store: wait for a share of the runtime store's gate")
                && line.contains("the gate, which list_runtime_delivery_authorities has waited")
        }),
        "no line names the read that the waiting call stands behind: {reported:?}"
    );
    assert!(
        reported.iter().any(|line| {
            line.contains("host store: wait for the runtime store's gate, whole")
                && line.contains("locked_for_test has held a scope")
        }),
        "no line names the call inside that the read waits for: {reported:?}"
    );

    drop(inside);
    listing
        .await
        .unwrap()
        .expect("the listing answers once the call inside returned");
    reader.await.unwrap().expect("the read answers");
}

// A call that waits for a share of the gate while a controller custody
// holds it whole says so.
#[tokio::test(start_paused = true)]
async fn a_call_that_waits_at_the_gate_names_the_custody_that_holds_it_whole() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let store = Arc::new(store);
    let claim = RuntimeStore::execution_custody(&*store)
        .expect("the store's execution custody")
        .try_acquire_governed()
        .expect("the governed claim");
    let custody = RuntimeStore::try_controller_mutation_custody(&*store, &claim)
        .expect("the controller custody");

    let reader = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            store
                .load_input_states(&LogicalRuntimeId::new("kept-out"))
                .await
        })
    };
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;

    let reported = still_pending(&lines);
    assert!(
        reported.iter().any(|line| {
            line.contains("host store: wait for a share of the runtime store's gate")
                && line.contains("the gate, held whole by try_controller_mutation_custody for")
        }),
        "no line names the custody that holds the gate whole: {reported:?}"
    );

    drop(custody);
    reader.await.unwrap().expect("the read answers");
}

// A call that waits for the image of the in-memory runtime store while a
// controller custody holds it says so.
#[tokio::test(start_paused = true)]
async fn a_call_that_waits_for_the_image_names_the_custody_that_holds_it() {
    let (lines, _capturing) = capture();
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let claim = RuntimeStore::execution_custody(store.as_ref())
        .expect("the store's execution custody")
        .try_acquire_governed()
        .expect("the governed claim");
    let custody = RuntimeStore::try_controller_mutation_custody(store.as_ref(), &claim)
        .expect("the controller custody");

    let reader = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            RuntimeStore::load_input_states(store.as_ref(), &LogicalRuntimeId::new("kept-out"))
                .await
        })
    };
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;

    let reported = still_pending(&lines);
    assert!(
        reported.iter().any(|line| {
            line.contains("runtime store: wait for the end of a controller custody")
                && line.contains("the in-memory image, in a controller custody for")
        }),
        "no line says that the image is in a controller custody: {reported:?}"
    );

    drop(custody);
    reader.await.unwrap().expect("the read answers");
}

// The record names the call that has the gate whole from its take to its
// release, and a call that waits to have it whole only while it is queued.
#[tokio::test]
async fn the_gate_names_who_has_it_whole_and_who_waits_to() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let store = Arc::new(store);
    assert_eq!(store.whole_gate_calls_for_test(), (None, None));

    let whole = store.hold_whole_gate_for_test().await;
    assert_eq!(
        store.whole_gate_calls_for_test(),
        (Some("hold_whole_gate_for_test"), None)
    );
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.list_runtime_delivery_authorities().await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        store.whole_gate_calls_for_test(),
        (
            Some("hold_whole_gate_for_test"),
            Some("list_runtime_delivery_authorities")
        ),
        "the queued read is named as waiting, behind the call that has the gate"
    );

    drop(whole);
    listing.await.unwrap().expect("the listing answers");
    assert_eq!(
        store.whole_gate_calls_for_test(),
        (None, None),
        "a gate let go names no call"
    );
}

// A read that leaves the gate's queue, because its bound passed or because
// it was dropped, is named as waiting no more.
#[tokio::test(start_paused = true)]
async fn a_read_that_leaves_the_gates_queue_is_named_as_waiting_no_more() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let waiting = Some("list_runtime_delivery_authorities");

    // A call that stays inside: the read queues behind it.
    let inside = store
        .locked_for_test(&[ScopeId::new(RUNTIME_FAMILY, "stays-inside")])
        .await
        .expect("the call's locks");
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.list_runtime_delivery_authorities().await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert_eq!(store.whole_gate_calls_for_test(), (None, waiting));

    // Its first bound passes: it is out of the queue for a moment, then in
    // it again.
    let bound = realm.timing().max_commit_latency();
    tokio::time::sleep(bound + Duration::from_millis(25)).await;
    assert_eq!(
        store.whole_gate_calls_for_test(),
        (None, None),
        "a read that stepped out of the queue is still named as waiting"
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(store.whole_gate_calls_for_test(), (None, waiting));

    listing.abort();
    assert!(
        listing.await.is_err_and(|ended| ended.is_cancelled()),
        "the queued read is dropped"
    );
    assert_eq!(
        store.whole_gate_calls_for_test(),
        (None, None),
        "a dropped read is still named as waiting"
    );
    drop(inside);
}
