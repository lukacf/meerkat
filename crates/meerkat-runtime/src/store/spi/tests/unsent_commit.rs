//! A commit that changed memory and sent nothing waits for a stopped writer.
//!
//! A store call checks the lease before it changes memory, and its commit
//! checks it once more before its first batch ([`SpiRealm::commit`]). A
//! writer that stops in between (a renew failed, or its window ran out)
//! makes that last check join the re-acquire in flight, or start one. Memory
//! already holds the change by then, so a failure there can only poison the
//! call's scopes, which then refuse until the realm is opened again. A
//! re-acquire that fails without showing another writer says nothing about
//! the batch, which never left. So the commit waits: it checks again when an
//! attempt resumes the writer, and once per renew interval otherwise, within
//! its retry budget, and it poisons only when no attempt resumed the writer
//! by then. Another writer ends the wait at the check that finds it. While
//! it waits the commit counts as a slow settle, so a read across scopes does
//! not queue for the adapter's gate behind it and hold every other call
//! back.
//!
//! The rows run on paused time, with a 1 s renew interval and a 3 s lease (a
//! 2 s self-fence window).

use super::*;

/// The retry budget of the row in which the budget ends the wait.
const BUDGET: Duration = Duration::from_secs(5);

/// The rows' timing: a renew every second, a 3 s lease.
fn timing() -> FenceTiming {
    FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(3)).unwrap()
}

/// A realm over `host` with the default configuration and no adapter: the
/// row commits as an adapter does once memory changed.
async fn realm_over(host: &Arc<TestHost>) -> Arc<SpiRealm> {
    SpiRealm::open(Arc::clone(host) as _, SpiRealmConfig::default())
        .await
        .expect("realm opens")
}

/// The scope the realm rows write.
fn scope() -> ScopeId {
    ScopeId::new(TEST_FAMILY, "unsent")
}

/// One pinned entry holding `value`.
fn entry(value: &[u8]) -> ScopeDelta {
    ScopeDelta::Changes(vec![("pin".into(), Some(Arc::new(value.to_vec())))])
}

/// Stop the writer: its next renew answers `Unavailable`, and so do the next
/// `failing` acquires.
async fn stop_the_writer(host: &TestHost, realm: &SpiRealm, failing: u32) {
    {
        let mut faults = host.faults.lock().unwrap();
        faults.renew_unavailable = 1;
        faults.acquire_unavailable = failing;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        !realm.lease_is_live(),
        "the failed renew stopped the writer"
    );
}

/// How many commit calls the host got since its calls were last taken.
fn commit_calls(host: &TestHost) -> usize {
    host.take_calls()
        .iter()
        .filter(|call| matches!(call, HostCall::Commit { .. }))
        .count()
}

/// A commit of one entry to [`scope`] on a task of its own.
fn commit_on_its_task(
    realm: &Arc<SpiRealm>,
    value: &'static [u8],
) -> tokio::task::JoinHandle<Result<(), SpiError>> {
    let realm = Arc::clone(realm);
    tokio::spawn(async move { commit_one(&realm, &scope(), entry(value)).await })
}

/// Whether a commit comes to wait for the lease: it counts as slow then.
async fn a_commit_waits(realm: &SpiRealm) -> bool {
    let mut slow = realm.slow_settles();
    tokio::time::timeout(
        Duration::from_millis(100),
        slow.wait_for(|count| *count > 0),
    )
    .await
    .is_ok_and(|counted| counted.is_ok())
}

/// The value of the rows' entry as a new process loads it.
async fn reloaded_entry(host: &Arc<TestHost>, realm: Arc<SpiRealm>) -> Option<Vec<u8>> {
    let (_realm, image) = reload(host, realm).await;
    image.get("pin").map(|value| value.to_vec())
}

// The unchanged case: the re-acquire the commit joins grants. The commit
// goes on at once and its batch carries the new token.
#[tokio::test(start_paused = true)]
async fn a_commit_that_sent_nothing_lands_when_the_reacquire_it_joins_grants() {
    let host = Arc::new(TestHost::with_timing(timing()));
    let realm = realm_over(&host).await;
    let before = realm.fence();
    stop_the_writer(&host, &realm, 0).await;
    host.take_calls();
    let started = tokio::time::Instant::now();
    commit_one(&realm, &scope(), entry(b"one"))
        .await
        .expect("the commit lands");
    assert_eq!(
        started.elapsed(),
        Duration::ZERO,
        "the attempt it joined granted"
    );
    assert!(realm.fence() > before, "under the new token");
    assert_eq!(commit_calls(&host), 1);
    assert!(realm.poisoned_scopes().is_empty() && realm.realm_poisoned().is_none());
    assert_eq!(reloaded_entry(&host, realm).await, Some(b"one".to_vec()));
}

// One acquire fails and the next one grants. The commit waits for the
// attempt that resumes the writer and lands under its token; nothing is
// poisoned. Before, the first failed attempt ended the commit and poisoned
// its scope, which then refused until the realm was opened again although
// the writer resumed one renew interval later.
#[tokio::test(start_paused = true)]
async fn a_commit_that_sent_nothing_waits_out_a_failed_reacquire() {
    let host = Arc::new(TestHost::with_timing(timing()));
    let realm = realm_over(&host).await;
    let before = realm.fence();
    stop_the_writer(&host, &realm, 1).await;
    host.take_calls();
    let committed = commit_one(&realm, &scope(), entry(b"one")).await;
    assert!(
        committed.is_ok(),
        "nothing of the batch was sent, so one failed re-acquire does not end the commit: \
         {committed:?}"
    );
    assert!(
        realm.poisoned_scopes().is_empty() && realm.realm_poisoned().is_none(),
        "no scope refuses: {:?}",
        realm.poisoned_scopes()
    );
    assert!(
        realm.fence() > before,
        "the batch carries the token of the re-acquire that resumed the writer"
    );
    assert_eq!(commit_calls(&host), 1, "the batch was sent once");
    assert_eq!(*realm.slow_settles().borrow(), 0, "the wait ended");
    assert_eq!(
        reloaded_entry(&host, realm).await,
        Some(b"one".to_vec()),
        "the store holds the change"
    );
}

// The same through the runtime adapter: a store call that passed both of its
// lease checks and armed its scopes before the writer stopped. Its in-memory
// step and its commit run on the stopped writer.
#[tokio::test(start_paused = true)]
async fn a_store_call_past_its_lease_checks_waits_out_a_failed_reacquire() {
    let host = Arc::new(TestHost::with_timing(timing()));
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let runtime = LogicalRuntimeId::new("past-its-checks");
    let before = realm.fence();
    let parked = store.park_armed_calls_for_test().await;
    let call = {
        let store = Arc::clone(&store);
        let runtime = runtime.clone();
        tokio::spawn(async move {
            store
                .persist_input_state(
                    &runtime,
                    &persistable(StoredInputState::new_accepted(InputId::new())),
                )
                .await
        })
    };
    while store.parked_armed_calls_for_test().is_empty() {
        tokio::task::yield_now().await;
    }
    stop_the_writer(&host, &realm, 1).await;
    drop(parked);
    let written = call.await.unwrap();
    assert!(
        written.is_ok(),
        "nothing of the batch was sent, so one failed re-acquire does not fail the call: \
         {written:?}"
    );
    assert!(
        realm.poisoned_scopes().is_empty() && realm.realm_poisoned().is_none(),
        "no scope refuses: {:?}",
        realm.poisoned_scopes()
    );
    assert!(
        realm.fence() > before,
        "the batch carries the token of the re-acquire that resumed the writer"
    );
    assert_eq!(
        store.load_input_states(&runtime).await.unwrap().len(),
        1,
        "memory holds the change"
    );
    let store = Arc::try_unwrap(store).expect("the call released the store");
    let (_realm, reopened) = reopen(&host, (realm, store)).await;
    assert_eq!(
        reopened.load_input_states(&runtime).await.unwrap().len(),
        1,
        "the store holds the change"
    );
}

// No attempt resumes the writer. The commit checks again once per renew
// interval until its retry budget ends, then fails with the last attempt's
// failure and poisons its scope: memory holds a change the store never got.
// No batch was sent, and the realm keeps its fence. Before, the commit ended
// at the first failed attempt.
#[tokio::test(start_paused = true)]
async fn a_commit_that_sent_nothing_is_poisoned_only_when_its_retry_budget_ends() {
    let host = Arc::new(TestHost::with_timing(timing()));
    let realm = SpiRealm::open(
        Arc::clone(&host) as _,
        SpiRealmConfig {
            commit_retry_budget: BUDGET,
            ..SpiRealmConfig::default()
        },
    )
    .await
    .expect("realm opens");
    stop_the_writer(&host, &realm, 1000).await;
    host.take_calls();
    let started = tokio::time::Instant::now();
    let committed = commit_one(&realm, &scope(), entry(b"one")).await;
    let waited = started.elapsed();
    assert!(
        matches!(committed, Err(SpiError::LeaseLapsed(_))),
        "the last attempt's failure ends the commit: {committed:?}"
    );
    assert!(
        waited >= BUDGET && waited < BUDGET + Duration::from_millis(100),
        "the retry budget ends the wait, not the first failed attempt: {waited:?}"
    );
    assert_eq!(commit_calls(&host), 0, "no batch was sent");
    let poisoned = realm.poisoned_scopes();
    assert!(
        poisoned.len() == 1 && poisoned.iter().all(|refused| refused.id == scope()),
        "the commit's scope refuses: {poisoned:?}"
    );
    assert!(
        realm.realm_poisoned().is_none(),
        "the realm keeps its fence"
    );
    assert_eq!(*realm.slow_settles().borrow(), 0, "the wait ended");
}

// A commit that waited and gave up was never handed to the host, so nothing
// of it is remembered as unsettled: its scope is accepted at the version
// this writer last wrote and at no other. The scope exists; a second commit
// on it waits out its budget and fails. While the writer is still stopped
// another writer commits to that scope once, which leaves it at the very
// version the given up batch would have written, and the re-acquire reads
// that as another writer's.
#[tokio::test(start_paused = true)]
async fn a_commit_that_gave_up_waiting_is_not_remembered_as_unsettled() {
    let host = Arc::new(TestHost::with_timing(timing()));
    let realm = SpiRealm::open(
        Arc::clone(&host) as _,
        SpiRealmConfig {
            commit_retry_budget: BUDGET,
            ..SpiRealmConfig::default()
        },
    )
    .await
    .expect("realm opens");
    commit_one(&realm, &scope(), entry(b"one"))
        .await
        .expect("the scope exists");
    stop_the_writer(&host, &realm, 1000).await;
    let started = tokio::time::Instant::now();
    let gave_up = commit_one(&realm, &scope(), entry(b"two")).await;
    assert!(
        matches!(gave_up, Err(SpiError::LeaseLapsed(_))) && started.elapsed() >= BUDGET,
        "the commit waited out its budget: {gave_up:?} after {:?}",
        started.elapsed()
    );
    // Another process writes while this writer is stopped, then dies.
    host.faults.lock().unwrap().acquire_unavailable = 0;
    host.expire_lease();
    {
        let other = realm_over(&host).await;
        load_test_family(&other).await;
        commit_one(&other, &scope(), entry(b"three"))
            .await
            .expect("the other writer commits the scope's next version");
        drop(other);
    }
    host.expire_lease();
    // This writer's next tick re-acquires and lists.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        realm
            .realm_poisoned()
            .is_some_and(|cause| cause.contains("another writer committed")),
        "the given up batch is not remembered, so the scope's next version is another \
         writer's: {:?}",
        realm.realm_poisoned()
    );
}

// A waiting commit goes on when any attempt resumes the writer, here the
// attempt another call's check makes, and does not sit out the rest of its
// own pause with its scopes held.
#[tokio::test(start_paused = true)]
async fn a_waiting_commit_goes_on_when_an_attempt_resumes_the_writer() {
    let host = Arc::new(TestHost::with_timing(timing()));
    let realm = realm_over(&host).await;
    stop_the_writer(&host, &realm, 1).await;
    let commit = commit_on_its_task(&realm, b"one");
    assert!(
        a_commit_waits(&realm).await,
        "the commit waits for the lease"
    );
    // Well before the commit's own next check, one renew interval after the
    // attempt that failed.
    tokio::time::sleep(Duration::from_millis(200)).await;
    realm.ensure_lease().await.expect("the next attempt grants");
    let resumed = tokio::time::Instant::now();
    commit.await.unwrap().expect("the commit lands");
    assert_eq!(
        resumed.elapsed(),
        Duration::ZERO,
        "the commit went on when the writer resumed"
    );
    assert!(realm.poisoned_scopes().is_empty() && realm.realm_poisoned().is_none());
    assert_eq!(*realm.slow_settles().borrow(), 0, "the wait ended");
}

// Another process wrote while the commit waited. The next attempt finds the
// foreign batch and the realm is lost; the commit ends at its next check
// with the realm's refusal, not at its retry budget.
#[tokio::test(start_paused = true)]
async fn another_writer_ends_the_wait_of_a_commit_that_sent_nothing() {
    let host = Arc::new(TestHost::with_timing(timing()));
    let realm = realm_over(&host).await;
    stop_the_writer(&host, &realm, 1).await;
    let commit = commit_on_its_task(&realm, b"one");
    assert!(
        a_commit_waits(&realm).await,
        "the commit waits for the lease"
    );
    host.expire_lease();
    {
        let (other_realm, other_store) = open(&host).await;
        other_store
            .persist_input_state(
                &LogicalRuntimeId::new("foreign"),
                &persistable(StoredInputState::new_accepted(InputId::new())),
            )
            .await
            .unwrap();
        drop(other_store);
        drop(other_realm);
    }
    host.expire_lease();
    host.take_calls();
    let started = tokio::time::Instant::now();
    let committed = commit.await.unwrap();
    let waited = started.elapsed();
    assert!(
        matches!(committed, Err(SpiError::RealmPoisoned(_))),
        "the realm's refusal ends the commit: {committed:?}"
    );
    assert!(
        waited <= Duration::from_secs(1),
        "at the commit's next check, not at its retry budget: {waited:?}"
    );
    assert!(
        realm.realm_poisoned().is_some(),
        "the foreign batch poisons the realm"
    );
    assert_eq!(commit_calls(&host), 0, "the commit's batch was never sent");
    assert_eq!(*realm.slow_settles().borrow(), 0, "the wait ended");
}

// A commit that waits for the lease holds its adapter's gate shared, as a
// settling commit does. It counts as slow, so a read across scopes waits for
// the gate outside its queue: a read of another runtime is not held back
// behind it. The read across scopes answers once the commit landed.
#[tokio::test(start_paused = true)]
async fn a_commit_that_waits_for_the_lease_does_not_hold_back_other_runtimes() {
    let host = Arc::new(TestHost::with_timing(timing()));
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let healthy = LogicalRuntimeId::new("healthy");
    store
        .persist_input_state(
            &healthy,
            &persistable(StoredInputState::new_accepted(InputId::new())),
        )
        .await
        .expect("the healthy runtime lands");

    let parked = store.park_armed_calls_for_test().await;
    let waiting = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            store
                .persist_input_state(
                    &LogicalRuntimeId::new("waiting"),
                    &persistable(StoredInputState::new_accepted(InputId::new())),
                )
                .await
        })
    };
    while store.parked_armed_calls_for_test().is_empty() {
        tokio::task::yield_now().await;
    }
    stop_the_writer(&host, &realm, 1000).await;
    drop(parked);
    // The call's in-memory step runs, its commit meets the stopped writer,
    // and the attempt its check starts fails.
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert!(
        !waiting.is_finished(),
        "the call's commit waits for the lease"
    );

    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.list_runtime_delivery_authorities().await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !listing.is_finished(),
        "the read across scopes waits for the commit"
    );
    let read = tokio::time::timeout(
        Duration::from_millis(100),
        store.load_input_states(&healthy),
    )
    .await;
    assert!(
        read.is_ok(),
        "a read of another runtime waited behind the read across scopes for the waiting commit"
    );
    read.unwrap().expect("the healthy runtime reads");
    assert_eq!(
        *realm.slow_settles().borrow(),
        1,
        "the waiting commit counts as slow"
    );
    assert!(!waiting.is_finished(), "the commit still waits");

    // The store grants again: the commit lands, then the read across scopes
    // answers.
    host.faults.lock().unwrap().acquire_unavailable = 0;
    waiting
        .await
        .unwrap()
        .expect("the commit lands once an attempt resumed the writer");
    listing
        .await
        .unwrap()
        .expect("the read across scopes answers after the commit");
    assert!(realm.poisoned_scopes().is_empty() && realm.realm_poisoned().is_none());
    assert_eq!(*realm.slow_settles().borrow(), 0, "the wait ended");
}

// The read across scopes is already in the gate's queue, and a read of
// another runtime is queued behind it, when the commit comes to wait for the
// lease. The count rises at the commit's first failed check: the read across
// scopes leaves the queue, and the read of the other runtime goes on. The
// row above starts its read across scopes only once the commit waits, so
// that read never enters the queue there.
#[tokio::test(start_paused = true)]
async fn a_read_across_scopes_already_queued_leaves_the_queue_when_a_commit_comes_to_wait() {
    let host = Arc::new(TestHost::with_timing(timing()));
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let healthy = LogicalRuntimeId::new("healthy");
    store
        .persist_input_state(
            &healthy,
            &persistable(StoredInputState::new_accepted(InputId::new())),
        )
        .await
        .expect("the healthy runtime lands");

    let parked = store.park_armed_calls_for_test().await;
    let waiting = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            store
                .persist_input_state(
                    &LogicalRuntimeId::new("waiting"),
                    &persistable(StoredInputState::new_accepted(InputId::new())),
                )
                .await
        })
    };
    while store.parked_armed_calls_for_test().is_empty() {
        tokio::task::yield_now().await;
    }
    // The armed call holds the gate shared and counts as slow nowhere: the
    // read across scopes queues for the gate.
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.list_runtime_delivery_authorities().await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !listing.is_finished(),
        "the read across scopes is queued for the gate"
    );
    let read = {
        let store = Arc::clone(&store);
        let healthy = healthy.clone();
        tokio::spawn(async move { store.load_input_states(&healthy).await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !read.is_finished(),
        "the read of another runtime is queued behind the read across scopes"
    );
    stop_the_writer(&host, &realm, 1000).await;
    drop(parked);
    // The call's commit meets the stopped writer and its first check fails.
    let answered = tokio::time::timeout(Duration::from_millis(100), read).await;
    assert!(
        answered.is_ok(),
        "the read of another runtime stayed behind the read across scopes"
    );
    answered
        .unwrap()
        .unwrap()
        .expect("the healthy runtime reads");
    assert_eq!(
        *realm.slow_settles().borrow(),
        1,
        "the waiting commit counts as slow"
    );
    assert!(!waiting.is_finished() && !listing.is_finished());

    host.faults.lock().unwrap().acquire_unavailable = 0;
    waiting
        .await
        .unwrap()
        .expect("the commit lands once an attempt resumed the writer");
    listing
        .await
        .unwrap()
        .expect("the read across scopes answers after the commit");
    assert_eq!(*realm.slow_settles().borrow(), 0, "the wait ended");
}
