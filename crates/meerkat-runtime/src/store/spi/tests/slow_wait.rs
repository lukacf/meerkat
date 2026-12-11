//! A call that waits for a scope says who holds it: the scope, the store
//! call that has it, and for how long. The record behind that line names a
//! call only while it holds the scope: a scope let go for a call queued for
//! it is said to be let go until one of them has it. A call that waits for
//! the store's gate, or for the end of a controller custody of the
//! in-memory image, says what it waits behind in the same way. A line about
//! a wait for a scope or for the gate that still lasts ends with the call
//! that waits. The line that ends a reported wait names the lock alone.

use super::*;
use crate::store::release_thread::ReleaseThread;
use crate::store::spi::RUNTIME_FAMILY;
use crate::store::spi::handoff::{LockKey, ScopeWait};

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

/// The captured lines that hold `words`.
fn lines_with(lines: &Lines, words: &str) -> Vec<String> {
    String::from_utf8(lines.0.lock().expect("the captured lines").clone())
        .expect("captured lines are utf8")
        .lines()
        .filter(|line| line.contains(words))
        .map(str::to_owned)
        .collect()
}

/// The captured lines that report an await as still pending.
fn still_pending(lines: &Lines) -> Vec<String> {
    lines_with(lines, "watched await is still pending")
}

/// The captured lines that end a wait which was reported as pending.
fn ended_after_a_report(lines: &Lines) -> Vec<String> {
    lines_with(lines, "slow watched await finished")
}

/// How long a row lets the store's release thread stand still.
const RELEASE_THREAD_HELD: Duration = Duration::from_secs(10);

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

    // The line that ends the reported wait names the scope alone: the call
    // that waited has it by then, and holds it for no call to wait behind.
    let ended = ended_after_a_report(&lines);
    assert!(
        ended
            .iter()
            .any(|line| line.contains("scope=rt:held step=\"host store: wait for a scope\"")),
        "the line that ends the wait names more than the scope: {ended:?}"
    );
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
            .any(|line| line.contains("rt:unnamed held by a call that is not on record")),
        "no line says that the record has no holder for the scope: {reported:?}"
    );
    assert!(
        !reported.iter().any(|line| line.contains("locked_for_test")),
        "a line names a call that holds the scope no more: {reported:?}"
    );

    drop(unnamed);
    reader.await.unwrap().expect("the read answers");
}

// A scope let go for a call queued for it is that call's from then on, but
// the call has it only when its task runs again. A call that waits behind it
// meanwhile says that the scope was let go and has not been taken since: the
// call that held it holds it no more, and the call it went to does not hold
// it yet. The line names neither.
#[tokio::test(start_paused = true)]
async fn a_call_that_waits_for_a_scope_let_go_and_not_yet_taken_says_so() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let runtime_id = LogicalRuntimeId::new("passing");
    let scope = ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone());

    let first = store
        .locked_for_test(std::slice::from_ref(&scope))
        .await
        .expect("the scope locks");
    // The next call queues for the scope. This row polls it, no task does:
    // it runs again only when the row says so.
    let mut next = Box::pin(store.locked_for_test(std::slice::from_ref(&scope)));
    assert!(
        futures::poll!(next.as_mut()).is_pending(),
        "the next call waits for the scope"
    );
    // A read of the runtime queues behind it.
    let reader = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        tokio::spawn(async move { store.load_input_states(&runtime_id).await })
    };
    while realm.handoff().queued_for(&LockKey::Scope(scope.clone())) < 2 {
        tokio::task::yield_now().await;
    }

    // The first call lets the scope go. It is the next call's now, and that
    // call does not run.
    drop(first);
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;

    let reported = still_pending(&lines);
    assert!(
        reported.iter().any(|line| line
            .contains("rt:passing, let go 2000 ms ago and not yet taken by a call queued for it")),
        "no line says that the scope was let go and is not taken yet: {reported:?}"
    );
    assert!(
        !reported.iter().any(|line| line.contains("locked_for_test")),
        "a line names a call that holds the scope no more, or one that does not hold it yet: \
         {reported:?}"
    );

    let next = next.await.expect("the next call has the scope");
    drop(next);
    reader.await.unwrap().expect("the read answers");
}

// A scope whose release is on its way to the store's release thread is
// reported as let go from the moment its holder gave it up, before the call
// queued for it is handed it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scope_whose_release_is_on_its_way_is_named_as_let_go() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let scope = ScopeId::new(RUNTIME_FAMILY, "on-its-way");
    let cell = realm.cell(&scope);
    let wait = ScopeWait::new(realm.handoff(), &scope, &cell, None);

    let call = store
        .locked_for_test(std::slice::from_ref(&scope))
        .await
        .expect("the scope locks");
    let queued = tokio::spawn({
        let store = Arc::clone(&store);
        let scope = scope.clone();
        async move { store.locked_for_test(std::slice::from_ref(&scope)).await }
    });
    while realm.handoff().queued_for(&LockKey::Scope(scope.clone())) == 0 {
        tokio::task::yield_now().await;
    }
    let held = wait.to_string();
    assert!(
        held.starts_with("rt:on-its-way held by locked_for_test for "),
        "a held scope names its holder: {held}"
    );

    // The release thread stands still: a release sent to it stays on its
    // way until the row lets the thread go on.
    let (go_on, standing) = std::sync::mpsc::channel::<()>();
    ReleaseThread::of_process().make(Box::new(move || {
        let _ = standing.recv_timeout(RELEASE_THREAD_HELD);
    }));
    drop(call);
    let on_its_way = wait.to_string();
    assert!(
        on_its_way.starts_with("rt:on-its-way, let go ")
            && on_its_way.ends_with(
                " ms ago and not yet taken by a call queued for it, \
                 waited for by a call that gave no name"
            ),
        "a scope on its way to the call queued for it is not named as let go: {on_its_way}"
    );

    go_on.send(()).expect("the release thread goes on");
    let call = queued
        .await
        .unwrap()
        .expect("the queued call has the scope");
    let held = wait.to_string();
    assert!(
        held.starts_with("rt:on-its-way held by locked_for_test for "),
        "a scope a queued call took names that call: {held}"
    );
    drop(call);
}

// A scope is named as let go only until a call has it again, or no call is
// queued for it any more: a call that gave no name and took it from the
// queue, a call that took it at once while another was counted for it, and
// a queued call that gave up all end it. A scope let go in the same release
// with no call queued for it is not named as let go at all.
#[tokio::test]
async fn a_scope_is_named_as_let_go_only_until_a_call_has_it_or_none_is_queued() {
    const NOT_ON_RECORD: &str = "rt:taken-again held by a call that is not on record, waited for by a call that gave no name";
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let scope = ScopeId::new(RUNTIME_FAMILY, "taken-again");
    let cell = realm.cell(&scope);
    let record = realm.handoff();
    let wait = ScopeWait::new(record, &scope, &cell, None);
    let queued_calls = || record.queued_for(&LockKey::Scope(scope.clone()));
    let named = || async {
        store
            .locked_for_test(std::slice::from_ref(&scope))
            .await
            .expect("the scope locks")
    };

    // Taken from the queue by a call that gave no name.
    let call = named().await;
    let unnamed = tokio::spawn({
        let realm = Arc::clone(&realm);
        let scope = scope.clone();
        async move { realm.lock_scopes(std::slice::from_ref(&scope)).await }
    });
    while queued_calls() == 0 {
        tokio::task::yield_now().await;
    }
    drop(call);
    assert!(
        wait.to_string().contains(", let go "),
        "a scope handed to a queued call is let go until that call runs: {wait}"
    );
    let unnamed = unnamed.await.unwrap();
    assert_eq!(
        wait.to_string(),
        NOT_ON_RECORD,
        "a scope a call took from the queue without a name is named as let go still"
    );
    drop(unnamed);

    // Taken at once by a call that gave no name, while another call is
    // counted for it and has not joined the lock's own queue.
    let first = record
        .try_or_queue_scope(&scope, &cell, Some("first"))
        .expect("the scope is free");
    let counted = record
        .try_or_queue_scope(&scope, &cell, Some("counted"))
        .expect_err("the scope is taken");
    record.release(vec![first], None);
    assert!(
        wait.to_string().contains(", let go "),
        "a scope let go for a counted call is let go until a call has it: {wait}"
    );
    let at_once = record
        .try_or_queue_scope(&scope, &cell, None)
        .expect("the scope is free: the counted call has not joined its queue");
    assert_eq!(
        wait.to_string(),
        NOT_ON_RECORD,
        "a scope a call took at once is named as let go still"
    );
    drop(counted);
    record.release(vec![at_once], None);

    // Given up by the one call queued for it.
    let call = named().await;
    let gives_up = tokio::spawn({
        let store = Arc::clone(&store);
        let scope = scope.clone();
        async move {
            store
                .locked_for_test(std::slice::from_ref(&scope))
                .await
                .map(|_| ())
        }
    });
    while queued_calls() == 0 {
        tokio::task::yield_now().await;
    }
    drop(call);
    assert!(
        wait.to_string().contains(", let go "),
        "a scope handed to a queued call is let go until that call runs: {wait}"
    );
    gives_up.abort();
    assert!(
        gives_up.await.is_err_and(|ended| ended.is_cancelled()),
        "the queued call is dropped"
    );
    assert_eq!(queued_calls(), 0);
    assert_eq!(
        wait.to_string(),
        NOT_ON_RECORD,
        "a scope no call is queued for any more is named as let go still"
    );
    // Free again: a call takes it at once.
    drop(named().await);

    // Let go beside a scope that no call is queued for: only the scope with
    // a queue is named as let go. The other is free once the release is
    // made, and nothing is left to end a mark on it.
    let beside = ScopeId::new(RUNTIME_FAMILY, "taken-again-beside");
    let beside_cell = realm.cell(&beside);
    let beside_wait = ScopeWait::new(record, &beside, &beside_cell, None);
    let both = store
        .locked_for_test(&[scope.clone(), beside.clone()])
        .await
        .expect("both scopes lock");
    let queued = tokio::spawn({
        let store = Arc::clone(&store);
        let scope = scope.clone();
        async move {
            store
                .locked_for_test(std::slice::from_ref(&scope))
                .await
                .map(|_| ())
        }
    });
    while queued_calls() == 0 {
        tokio::task::yield_now().await;
    }
    drop(both);
    assert!(
        wait.to_string().contains(", let go "),
        "a scope handed to a queued call is let go until that call runs: {wait}"
    );
    assert_eq!(
        beside_wait.to_string(),
        "rt:taken-again-beside held by a call that is not on record, waited for by a call that gave no name",
        "a scope that no call was queued for is named as let go"
    );
    queued
        .await
        .unwrap()
        .expect("the queued call has the scope");
}

// One of two calls queued for a scope gives its wait up after the scope was
// let go. The scope is let go still, for the call that stayed, until that
// call has it: a wait that is given up ends the mark only when it was the
// last one counted. The row polls both queued calls itself, so no task
// takes the scope between the leave and the look.
#[tokio::test]
async fn a_scope_stays_let_go_while_another_call_is_still_queued_for_it() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let scope = ScopeId::new(RUNTIME_FAMILY, "two-queued");
    let cell = realm.cell(&scope);
    let record = realm.handoff();
    let wait = ScopeWait::new(record, &scope, &cell, None);
    let queued_calls = || record.queued_for(&LockKey::Scope(scope.clone()));

    let call = store
        .locked_for_test(std::slice::from_ref(&scope))
        .await
        .expect("the scope locks");
    let mut gives_up = Box::pin(store.locked_for_test(std::slice::from_ref(&scope)));
    assert!(
        futures::poll!(gives_up.as_mut()).is_pending(),
        "the first queued call waits"
    );
    let mut stays = Box::pin(store.locked_for_test(std::slice::from_ref(&scope)));
    assert!(
        futures::poll!(stays.as_mut()).is_pending(),
        "the second queued call waits"
    );
    assert_eq!(queued_calls(), 2);

    drop(call);
    assert!(
        wait.to_string().contains(", let go "),
        "a scope let go for two queued calls is not named as let go: {wait}"
    );
    drop(gives_up);
    assert_eq!(queued_calls(), 1);
    assert!(
        wait.to_string().contains(", let go "),
        "a scope another call is still queued for is named as let go no more: {wait}"
    );
    let stays = stays.await.expect("the call that stayed has the scope");
    let held = wait.to_string();
    assert!(
        held.starts_with("rt:two-queued held by locked_for_test for "),
        "the call that stayed is not named as the holder: {held}"
    );
    drop(stays);
}

// A call that changed a scope it did not lock poisons that scope under the
// scope's lock. It takes that lock by a try and lets it go through the
// realm's record, as every lock a call holds: the record, which names a
// scope as let go when it is let go through it with a call queued, names
// this one as let go at that moment. No call of the store changes a scope
// it did not lock, so a test cannot make a real stray touch: the row asks
// the commit through an entry that only tests compile.
#[tokio::test(start_paused = true)]
async fn a_scope_poisoned_for_a_stray_touch_is_let_go_through_the_record() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let stray = ScopeId::new(RUNTIME_FAMILY, "stray");
    let cell = realm.cell(&stray);
    let record = realm.handoff();
    let wait = ScopeWait::new(record, &stray, &cell, None);

    // A call is counted for the scope, and the scope is free: its holder let
    // it go before the counted call joined the lock's own queue.
    let first = record
        .try_or_queue_scope(&stray, &cell, None)
        .expect("the scope is free");
    let counted = record
        .try_or_queue_scope(&stray, &cell, None)
        .expect_err("the scope is taken");
    record.release(vec![first], None);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        wait.to_string(),
        "rt:stray, let go 1000 ms ago and not yet taken by a call queued for it, waited for by a call that gave no name"
    );

    // A call that locked another runtime's scope and changed this one.
    let locked = store
        .locked_for_test(&[ScopeId::new(RUNTIME_FAMILY, "locked")])
        .await
        .expect("the call's own scope locks");
    let refused = store
        .prepare_commit_of_a_stray_touch_for_test(locked.guards(), "stray")
        .await;
    assert!(
        matches!(refused, Err(SpiError::Misuse(_))),
        "a stray touch is refused as a misuse: {refused:?}"
    );
    drop(locked);
    assert!(
        cell.try_lock()
            .expect("the poisoned scope is free again")
            .poison()
            .is_some(),
        "the stray scope is poisoned"
    );
    assert_eq!(
        wait.to_string(),
        "rt:stray, let go 0 ms ago and not yet taken by a call queued for it, waited for by a call that gave no name",
        "the poison's lock was not let go through the record"
    );
    drop(counted);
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
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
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

    // The line that ends the read's reported wait for the gate whole names
    // the gate alone: the read has it by then.
    let ended = ended_after_a_report(&lines);
    assert!(
        ended.iter().any(|line| line.contains(
            "scope=the gate step=\"host store: wait for the runtime store's gate, whole\""
        )),
        "the line that ends the wait for the gate whole names more than the gate: {ended:?}"
    );
}

// The line that ends a reported wait for a share of the gate names the gate
// alone, and not a cross-scope read that queued for the gate whole behind
// the call.
#[tokio::test(start_paused = true)]
async fn the_line_that_ends_a_wait_for_a_share_names_no_read_queued_behind_it() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let store = Arc::new(store);

    // The gate is held whole. A read queues for a share of it, and a
    // cross-scope read queues for the gate whole behind that read.
    let whole = store.hold_whole_gate_for_test().await;
    let reader = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            store
                .load_input_states(&LogicalRuntimeId::new("kept-out"))
                .await
        })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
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
        "the cross-scope read is queued for the gate whole"
    );
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;
    let reported = still_pending(&lines);
    assert!(
        reported.iter().any(|line| {
            line.contains("host store: wait for a share of the runtime store's gate")
                && line.contains("the gate, held whole by hold_whole_gate_for_test for")
        }),
        "no line names the call that holds the gate whole: {reported:?}"
    );

    // The gate is let go: the read has its share, and the cross-scope read
    // is still queued, behind it.
    drop(whole);
    reader.await.unwrap().expect("the read answers");
    listing.await.unwrap().expect("the listing answers");

    let ended = ended_after_a_report(&lines);
    assert!(
        ended.iter().any(|line| line.contains(
            "scope=the gate step=\"host store: wait for a share of the runtime store's gate\""
        )),
        "the line that ends the wait for a share names more than the gate: {ended:?}"
    );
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

    // The line that ends the reported wait names the image alone: the
    // custody has ended by then.
    let ended = ended_after_a_report(&lines);
    assert!(
        ended.iter().any(|line| line.contains(
            "scope=the in-memory image step=\"runtime store: wait for the end of a controller \
             custody\""
        )),
        "the line that ends the wait names a custody that has ended: {ended:?}"
    );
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

// A read that leaves the gate's queue, because a commit inside settles
// slowly or because it was dropped, is named as waiting no more.
#[tokio::test(start_paused = true)]
async fn a_read_that_leaves_the_gates_queue_is_named_as_waiting_no_more() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let waiting = Some("list_runtime_delivery_authorities");

    // A commit that the host holds open: its call stays inside the gate,
    // and the read queues behind it.
    let held_open = Arc::new(tokio::sync::Notify::new());
    *host.commit_gate.lock().unwrap() = Some(Arc::clone(&held_open));
    let started = host.commits_started.load(Ordering::Acquire);
    let held = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            store
                .persist_input_state(
                    &LogicalRuntimeId::new("held"),
                    &persistable(StoredInputState::new_accepted(InputId::new())),
                )
                .await
        })
    };
    while host.commits_started.load(Ordering::Acquire) == started {
        tokio::task::yield_now().await;
    }
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.list_runtime_delivery_authorities().await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert_eq!(store.whole_gate_calls_for_test(), (None, waiting));

    // The commit outlasts the host's declared longest commit and counts as
    // slow: the read leaves the queue and waits outside it.
    let declared = realm.timing().max_commit_latency();
    tokio::time::sleep(declared + Duration::from_millis(25)).await;
    assert_eq!(
        *realm.slow_settles().borrow(),
        1,
        "the held commit counts as slow"
    );
    assert_eq!(
        store.whole_gate_calls_for_test(),
        (None, None),
        "a read that left the queue for a slow settle is still named as waiting"
    );

    // The commit lands, and the read answers.
    *host.commit_gate.lock().unwrap() = None;
    held_open.notify_one();
    held.await.unwrap().expect("the held batch lands");
    listing
        .await
        .unwrap()
        .expect("the listing answers after the held commit");
    assert_eq!(store.whole_gate_calls_for_test(), (None, None));

    // A read that is dropped while it is queued, behind a call that stays
    // inside.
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

/// The captured lines that report a wait for a share of the store's gate as
/// still pending.
fn share_waits_reported(lines: &Lines) -> Vec<String> {
    still_pending(lines)
        .into_iter()
        .filter(|line| line.contains("host store: wait for a share of the runtime store's gate"))
        .collect()
}

// A read of a session that leaves the gate's queue because the session's
// view was published. The gate is held whole, and the row holds the
// session's scope: the session has no view, so its status read can build
// none, and queues for a share of the gate. A call outside the list queues
// behind it. Both waits last and are reported. Then the session's view is
// published under the scope: the read answers from it and leaves the queue.
// The record counts it no more and the call behind it stays where it was.
// The wait of the read that left is reported no further, and ends no
// reported wait: the next report of a wait for a share is the other call's
// alone, and so is the line that ends one.
#[tokio::test(start_paused = true)]
async fn a_read_that_leaves_the_gates_queue_for_a_published_view_is_counted_and_reported_no_more() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let (_session, runtime_id, _base) = super::held_save_reads::committed_session(&store).await;

    // The row has the session's scope, and the session has no view.
    let cell = realm.cell(&ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone()));
    let state = cell.lock().await;
    store.drop_committed_session_for_test(&runtime_id);
    let whole = store.hold_whole_gate_for_test().await;

    let leaving = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        tokio::spawn(async move { store.load_machine_lifecycle_record(&runtime_id).await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        store.queued_for_the_gate_for_test(),
        1,
        "the status read is queued for a share of the gate"
    );
    let behind = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            store
                .load_input_states(&LogicalRuntimeId::new("another"))
                .await
        })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        store.queued_for_the_gate_for_test(),
        2,
        "the call behind the read is queued for a share too"
    );
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;
    let reported = share_waits_reported(&lines);
    assert_eq!(
        reported.len(),
        2,
        "both waits for a share are reported: {reported:?}"
    );

    // The view is published under the scope the row holds.
    store.publish_committed_session_for_test(&state).await;
    let published = tokio::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(1), leaving)
        .await
        .expect("the status read answers once the view is published")
        .expect("the read's task")
        .expect("the lifecycle record");
    assert_eq!(
        tokio::time::Instant::now(),
        published,
        "the read took time once the view was published"
    );
    assert_eq!(
        store.queued_for_the_gate_for_test(),
        1,
        "the read that answered left the gate's queue, and the call behind it stayed"
    );
    assert!(!behind.is_finished(), "the gate is still held whole");

    // Past the next report of a wait that lasts: one wait for a share is
    // left to report.
    tokio::time::sleep(meerkat_core::slow_await::SLOW_AWAIT_REPEAT).await;
    let reported = share_waits_reported(&lines);
    assert_eq!(
        reported.len(),
        3,
        "the read that left the queue is reported as waiting no more: {reported:?}"
    );

    drop(whole);
    drop(state);
    behind
        .await
        .unwrap()
        .expect("the call behind gets its share once the gate is let go");
    assert_eq!(store.queued_for_the_gate_for_test(), 0);
    let ended: Vec<String> = ended_after_a_report(&lines)
        .into_iter()
        .filter(|line| line.contains("host store: wait for a share of the runtime store's gate"))
        .collect();
    assert_eq!(
        ended.len(),
        1,
        "one reported wait for a share ended with a share, the other call's: {ended:?}"
    );
}

// The key of a continuation key binding holds the binding's owner and a key
// that a caller supplied. A line about a wait for such a scope names the
// scope by its family alone: neither the line that reports the wait, nor
// the line that ends it, nor any other line the wait writes carries the key.
#[tokio::test(start_paused = true)]
async fn a_line_about_a_wait_for_a_key_binding_leaves_its_key_out() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let store = Arc::new(store);
    let scope = ScopeId::new(
        crate::store::spi::runtime::KEY_BINDING_FAMILY,
        "9:the-ownerthe-callers-key",
    );

    let held = store
        .locked_for_test(std::slice::from_ref(&scope))
        .await
        .expect("the scope locks");
    let waiting = tokio::spawn({
        let store = Arc::clone(&store);
        let scope = scope.clone();
        async move {
            store
                .locked_for_test(std::slice::from_ref(&scope))
                .await
                .map(|_| ())
        }
    });
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;

    let reported = still_pending(&lines);
    assert!(
        reported
            .iter()
            .any(|line| line.contains("scope=a ck scope held by locked_for_test for ")),
        "no line names the scope by its family, with the call that holds it: {reported:?}"
    );

    drop(held);
    waiting
        .await
        .unwrap()
        .expect("the waiting call has the scope");
    let ended = ended_after_a_report(&lines);
    assert!(
        ended
            .iter()
            .any(|line| line.contains("scope=a ck scope step=\"host store: wait for a scope\"")),
        "the line that ends the wait does not name the scope by its family alone: {ended:?}"
    );
    let every = lines_with(&lines, "");
    assert!(
        !every
            .iter()
            .any(|line| line.contains("the-owner") || line.contains("the-callers-key")),
        "a line carries the key of a key-binding scope: {every:?}"
    );
}

// A line about a wait that still lasts says which store call waits, beside
// the call it waits behind: of several stalled calls the log then says which
// is which. The line that ends the wait names the scope alone, as before.
#[tokio::test(start_paused = true)]
async fn a_call_that_waits_for_a_scope_says_which_call_it_is() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let store = Arc::new(store);
    let runtime_id = LogicalRuntimeId::new("named");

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
        reported.iter().any(|line| {
            line.contains("rt:named held by persist_input_state for ")
                && line.contains(" ms, waited for by load_input_states")
        }),
        "no line names the call that waits beside the call that holds the scope: {reported:?}"
    );

    *host.commit_gate.lock().unwrap() = None;
    held_open.notify_one();
    writer.await.unwrap().expect("the held write lands");
    reader.await.unwrap().expect("the read answers");

    let ended = ended_after_a_report(&lines);
    assert!(
        ended
            .iter()
            .any(|line| line.contains("scope=rt:named step=\"host store: wait for a scope\"")),
        "the line that ends the wait names more than the scope: {ended:?}"
    );
}

// A call that takes its scopes through the realm without a name
// (`SpiRealm::lock_scopes`) says in the line about its wait that it gave
// none.
#[tokio::test(start_paused = true)]
async fn a_call_without_a_name_that_waits_for_a_scope_says_that_it_gave_none() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
    let scope = ScopeId::new(RUNTIME_FAMILY, "quiet");

    let held = store
        .locked_for_test(std::slice::from_ref(&scope))
        .await
        .expect("the scope locks");
    let waiting = tokio::spawn({
        let realm = Arc::clone(&realm);
        let scope = scope.clone();
        async move { drop(realm.lock_scopes(std::slice::from_ref(&scope)).await) }
    });
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;

    let reported = still_pending(&lines);
    assert!(
        reported.iter().any(|line| {
            line.contains("rt:quiet held by locked_for_test for ")
                && line.contains(" ms, waited for by a call that gave no name")
        }),
        "no line says that the call that waits gave no name: {reported:?}"
    );

    drop(held);
    waiting.await.expect("the waiting call has the scope");
}

// A call that waits for a share of the store's gate says which call it is.
// The line that ends the wait names the gate alone, as before.
#[tokio::test(start_paused = true)]
async fn a_call_that_waits_for_a_share_of_the_gate_says_which_call_it_is() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let store = Arc::new(store);

    let whole = store.hold_whole_gate_for_test().await;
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
                && line.contains("the gate, held whole by hold_whole_gate_for_test for ")
                && line.contains(" ms, waited for by load_input_states")
        }),
        "no line names the call that waits for its share of the gate: {reported:?}"
    );

    drop(whole);
    reader.await.unwrap().expect("the read answers");

    let ended = ended_after_a_report(&lines);
    assert!(
        ended.iter().any(|line| line.contains(
            "scope=the gate step=\"host store: wait for a share of the runtime store's gate\""
        )),
        "the line that ends the wait for a share names more than the gate: {ended:?}"
    );
}

// A mob host call takes its share of the store's gate under its own method's
// name, as a session's call does: what the line says it waits behind ends
// with that method, and the wait's step follows it.
#[tokio::test(start_paused = true)]
async fn a_mob_host_call_that_waits_for_a_share_of_the_gate_says_which_call_it_is() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let store = Arc::new(store);

    let whole = store.hold_whole_gate_for_test().await;
    let reader = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.load_mob_host_binding("kept-out").await })
    };
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;

    let reported = still_pending(&lines);
    assert!(
        reported.iter().any(|line| {
            line.contains("the gate, held whole by hold_whole_gate_for_test for ")
                && line.contains(
                    " ms, waited for by load_mob_host_binding \
                     step=\"host store: wait for a share of the runtime store's gate\"",
                )
        }),
        "no line ends what the mob host call waits behind with that call's name: {reported:?}"
    );

    drop(whole);
    assert_eq!(
        reader.await.unwrap().expect("the read answers"),
        None,
        "a mob without a binding has one"
    );
}

// A cross-scope read that waits for the store's gate whole says which call
// it is. The line that ends the wait names the gate alone, as before.
#[tokio::test(start_paused = true)]
async fn a_read_that_waits_for_the_gate_whole_says_which_call_it_is() {
    let (lines, _capturing) = capture();
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let store = Arc::new(store);

    // A call that stays inside: it holds a share of the gate and a scope.
    let inside = store
        .locked_for_test(&[ScopeId::new(RUNTIME_FAMILY, "stays-inside")])
        .await
        .expect("the call's locks");
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.list_runtime_delivery_authorities().await })
    };
    tokio::time::sleep(
        meerkat_core::slow_await::SLOW_AWAIT_WARN_AFTER + Duration::from_millis(100),
    )
    .await;

    let reported = still_pending(&lines);
    assert!(
        reported.iter().any(|line| {
            line.contains("host store: wait for the runtime store's gate, whole")
                && line.contains("locked_for_test has held a scope for ")
                && line.contains(" ms, waited for by list_runtime_delivery_authorities")
        }),
        "no line names the read that waits for the gate whole: {reported:?}"
    );

    drop(inside);
    listing
        .await
        .unwrap()
        .expect("the listing answers once the call inside returned");

    let ended = ended_after_a_report(&lines);
    assert!(
        ended.iter().any(|line| line.contains(
            "scope=the gate step=\"host store: wait for the runtime store's gate, whole\""
        )),
        "the line that ends the wait for the gate whole names more than the gate: {ended:?}"
    );
}
