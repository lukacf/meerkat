//! A commit that changed memory and sent nothing waits for a stopped writer.
//!
//! A store call checks the lease before it changes memory, and its commit
//! checks it once more before its first batch ([`SpiRealm::commit`]). A
//! writer that stops in between (a renew failed, or its window ran out)
//! makes that last check join the re-acquire in flight, or start one. Memory
//! already holds the change by then, so a failure there can only poison the
//! call's scopes, which then refuse until the realm is opened again. A
//! re-acquire that fails without showing another writer says nothing about
//! the batch, which never left. So the commit waits for an attempt that
//! resumes the writer, within its retry budget, and it poisons only when
//! none did by then.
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
