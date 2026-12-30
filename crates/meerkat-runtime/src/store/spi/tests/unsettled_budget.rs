//! A batch whose outcome stays unknown past its retry budget is judged by
//! what the store holds for its scope, read again: never by the writer.
//!
//! An adapter may answer a commit `Indeterminate` (the batch may or may not
//! have landed) and then, as its outage goes on, `Unavailable` to every retry
//! and every head read. No answer settles the batch: the settle runs its whole
//! retry budget while the writer's window stays open, then fails the write,
//! typed (`RuntimeStoreError::UnsettledPastRetryBudget`), and poisons the
//! scopes the batch touched, and the realm keeps its fence. The writer judges
//! nothing itself, neither from the last answer nor once the store answers
//! again: the poisoned scope refuses until a reopen, or a recovery of the
//! scope after its writer acquired its fence again, loads what the store
//! holds. In these rows the writer never stops, so the reopen loads it.
//!
//! The rows run on real time, as the realm's clock is the runtime's clock on
//! this branch and the system clock before it, with a short retry budget.

use crate::store::InputStateRow;

use super::*;

/// The rows' retry budget: a few retries, well inside the writer's 20 s
/// self-fence window, so the budget alone ends the settle.
const BUDGET: Duration = Duration::from_secs(2);

/// The runtime each row writes.
fn runtime() -> LogicalRuntimeId {
    LogicalRuntimeId::new("unsettled")
}

/// Open a realm over `host` with the rows' retry budget and write one input
/// state for [`runtime`] while the store answers the batch's first attempt
/// `Indeterminate`, having applied it when `applied`, and then `Unavailable`
/// to every retry and head read. Checks that the settle ran its retry budget,
/// failed the write and poisoned the runtime's scope only, and that the realm
/// still refuses the scope once the store answers again. Returns the realm
/// and store, and the input the write carried.
async fn unsettled_past_its_budget(
    host: &Arc<TestHost>,
    applied: bool,
) -> ((Arc<SpiRealm>, SpiRuntimeStore), InputId) {
    let realm = SpiRealm::open(
        Arc::clone(host) as _,
        SpiRealmConfig {
            commit_retry_budget: BUDGET,
            ..SpiRealmConfig::default()
        },
    )
    .await
    .expect("realm opens");
    let store = SpiRuntimeStore::open(Arc::clone(&realm))
        .await
        .expect("store opens");
    let opened = (realm, store);
    {
        let mut faults = host.faults.lock().unwrap();
        if applied {
            faults.indeterminate_after_apply = 1;
            faults.landed_retry_unavailable = 1000;
        } else {
            faults.indeterminate_without_apply = 1;
            faults.unavailable = 1000;
        }
        faults.load_head_unavailable = 1000;
    }
    host.take_calls();
    let input = InputId::new();
    let started = std::time::Instant::now();
    let written = opened
        .1
        .persist_input_state(
            &runtime(),
            &persistable(StoredInputState::new_accepted(input.clone())),
        )
        .await;
    let elapsed = started.elapsed();
    let calls = host.take_calls();
    let commits = calls
        .iter()
        .filter(|call| matches!(call, HostCall::Commit { .. }))
        .count();
    let head_reads = calls
        .iter()
        .filter(|call| matches!(call, HostCall::LoadHead { .. }))
        .count();
    assert!(
        commits >= 2 && head_reads >= 1,
        "the answers changed mid-settle: {commits} attempts, {head_reads} head reads"
    );
    assert!(
        matches!(&written, Err(RuntimeStoreError::UnsettledPastRetryBudget { cause })
            if cause.ends_with("last answer: unavailable: injected)")),
        "the write fails typed, its outcome unknown, with the last answer: {written:?}"
    );
    // The typed error says the budget, not the window, ended the settle: it
    // ends once its next pause would pass the budget, so never later than
    // the budget (with room for a loaded runner's scheduling; the test's
    // clock starts before the settle's).
    assert!(
        elapsed <= BUDGET + Duration::from_secs(1),
        "the retry budget ended the settle, after {elapsed:?}"
    );
    assert_eq!(
        host.commit_count(),
        u64::from(applied),
        "the store holds the batch only when it applied it"
    );
    {
        let mut faults = host.faults.lock().unwrap();
        faults.landed_retry_unavailable = 0;
        faults.unavailable = 0;
        faults.load_head_unavailable = 0;
    }
    // The store answers again: the realm still refuses the scope, and serves
    // the others.
    let refused = opened.1.load_input_states(&runtime()).await;
    assert!(
        matches!(&refused, Err(RuntimeStoreError::ScopeRefused { scopes })
            if scopes.len() == 1 && scopes[0].scope == "rt:unsettled"),
        "the unsettled batch's scope stays poisoned: {refused:?}"
    );
    assert!(
        opened.1.refuses_runtime_until_reopen(&runtime()),
        "the store says it refuses the runtime until the reopen"
    );
    assert!(
        !opened
            .1
            .refuses_runtime_until_reopen(&LogicalRuntimeId::new("other")),
        "and no other runtime"
    );
    assert!(
        opened.0.realm_poisoned().is_none(),
        "{:?}",
        opened.0.realm_poisoned()
    );
    assert!(opened.0.lease_is_live());
    opened
        .1
        .persist_input_state(
            &LogicalRuntimeId::new("other"),
            &persistable(StoredInputState::new_accepted(InputId::new())),
        )
        .await
        .expect("another runtime writes");
    (opened, input)
}

// The store applied the batch, so a reopen loads it, written once, and the
// runtime writes on.
#[tokio::test]
async fn a_batch_that_landed_unsettled_past_its_budget_is_judged_by_the_reopen() {
    let host = Arc::new(TestHost::new());
    let (opened, input) = unsettled_past_its_budget(&host, true).await;
    let commits = host.commit_count();
    let reopened = reopen(&host, opened).await;
    assert!(
        !reopened.1.refuses_runtime_until_reopen(&runtime()),
        "the reopened realm refuses nothing"
    );
    let rows = reopened
        .1
        .load_input_states(&runtime())
        .await
        .expect("the reopened realm serves the runtime");
    assert!(
        matches!(rows.as_slice(), [InputStateRow::Decoded(row)] if row.state.input_id == input),
        "the reopen loads the batch the store holds: {rows:?}"
    );
    assert_eq!(host.commit_count(), commits, "nothing was written again");
    reopened
        .1
        .persist_input_state(
            &runtime(),
            &persistable(StoredInputState::new_accepted(InputId::new())),
        )
        .await
        .expect("the runtime writes on");
}

// The store applied nothing, though it first answered `Indeterminate`, so a
// reopen loads no input for the runtime, writes nothing in its place, and the
// runtime writes again.
#[tokio::test]
async fn a_batch_that_never_landed_unsettled_past_its_budget_is_judged_by_the_reopen() {
    let host = Arc::new(TestHost::new());
    let (opened, _input) = unsettled_past_its_budget(&host, false).await;
    let commits = host.commit_count();
    let reopened = reopen(&host, opened).await;
    let rows = reopened
        .1
        .load_input_states(&runtime())
        .await
        .expect("the reopened realm serves the runtime");
    assert!(rows.is_empty(), "the reopen loads no input: {rows:?}");
    assert_eq!(host.commit_count(), commits, "nothing was written again");
    reopened
        .1
        .persist_input_state(
            &runtime(),
            &persistable(StoredInputState::new_accepted(InputId::new())),
        )
        .await
        .expect("the runtime writes again");
}

// A second writer can update an existing scope from the very version the
// stopped writer last saw. The next version alone then says nothing about
// whose batch landed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NextVersion {
    Absent,
    Ours,
    Foreign,
}

async fn reacquire_after_an_unsettled_update(next: NextVersion) {
    let timing = FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(3)).unwrap();
    let host = Arc::new(TestHost::with_timing(timing));
    let realm = SpiRealm::open(
        Arc::clone(&host) as _,
        SpiRealmConfig {
            commit_retry_budget: Duration::from_millis(50),
            ..SpiRealmConfig::default()
        },
    )
    .await
    .unwrap();
    let store = SpiRuntimeStore::open(Arc::clone(&realm)).await.unwrap();
    let input = || persistable(StoredInputState::new_accepted(InputId::new()));
    store
        .persist_input_state(&runtime(), &input())
        .await
        .unwrap();
    let initial = host.scopes_of(ScopeKind::Session);
    assert_eq!(initial.len(), 1);
    let (name, before) = initial.first_key_value().unwrap();

    host.take_calls();
    {
        let mut faults = host.faults.lock().unwrap();
        if next == NextVersion::Ours {
            faults.indeterminate_after_apply = 1;
        } else {
            faults.indeterminate_without_apply = 1;
        }
        faults.load_head_unavailable = 1;
    }
    let write = store.persist_input_state(&runtime(), &input()).await;
    assert!(matches!(
        write,
        Err(RuntimeStoreError::UnsettledPastRetryBudget { .. })
    ));
    let attempted = host
        .take_calls()
        .into_iter()
        .find_map(|call| match call {
            HostCall::Commit { commit_id, .. } => Some(commit_id),
            _ => None,
        })
        .expect("an update was sent");
    let token = realm.fence();
    host.faults.lock().unwrap().renew_unavailable = 1;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!realm.lease_is_live());

    if next == NextVersion::Foreign {
        host.expire_lease();
        {
            let (_other_realm, other) = open(&host).await;
            other
                .persist_input_state(&runtime(), &input())
                .await
                .unwrap();
        }
        host.expire_lease();
    }
    let heads = host.scopes_of(ScopeKind::Session);
    assert_eq!(heads.len(), 1);
    let after = &heads[name];
    if next == NextVersion::Absent {
        assert_eq!(after.version, before.version);
        assert_eq!(after.commit_id, before.commit_id);
    } else {
        assert_eq!(Some(after.version), before.version.next());
        assert_eq!(
            after.commit_id.as_str() == attempted,
            next == NextVersion::Ours
        );
    }

    let commits = host.commit_count();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        host.commit_count(),
        commits,
        "the old batch was not retried"
    );
    if next == NextVersion::Foreign {
        assert!(
            realm.realm_poisoned().is_some(),
            "a different commit at our attempted version must keep this writer down"
        );
        assert!(!realm.lease_is_live());
        assert!(matches!(
            store
                .persist_input_state(&LogicalRuntimeId::new("other"), &input())
                .await,
            Err(RuntimeStoreError::RealmRefused { .. })
        ));
        assert_eq!(host.commit_count(), commits);
    } else {
        assert!(realm.lease_is_live());
        assert!(realm.fence() > token);
        store
            .persist_input_state(&LogicalRuntimeId::new("other"), &input())
            .await
            .unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn an_unsettled_update_does_not_hide_a_foreign_commit_at_the_same_version() {
    reacquire_after_an_unsettled_update(NextVersion::Foreign).await;
}

#[tokio::test(start_paused = true)]
async fn an_unsettled_update_that_landed_is_our_own_on_reacquire() {
    reacquire_after_an_unsettled_update(NextVersion::Ours).await;
}

#[tokio::test(start_paused = true)]
async fn an_unsettled_update_that_did_not_land_leaves_the_known_head_on_reacquire() {
    reacquire_after_an_unsettled_update(NextVersion::Absent).await;
}

// A revoke deletes a binding and writes its receipt in a single batch.
async fn bound_mob() -> (Arc<TestHost>, Arc<SpiRealm>, SpiRuntimeStore) {
    let timing = FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(3)).unwrap();
    let host = Arc::new(TestHost::with_timing(timing));
    let realm = SpiRealm::open(
        Arc::clone(&host) as _,
        SpiRealmConfig {
            commit_retry_budget: Duration::from_millis(50),
            ..SpiRealmConfig::default()
        },
    )
    .await
    .unwrap();
    let store = SpiRuntimeStore::open(Arc::clone(&realm)).await.unwrap();
    assert!(
        store
            .put_mob_host_binding_if_absent("mob", b"binding")
            .await
            .unwrap()
    );
    (host, realm, store)
}

async fn stop_bound_writer(host: &TestHost, realm: &SpiRealm) {
    host.faults.lock().unwrap().renew_unavailable = 1;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!realm.lease_is_live());
    host.expire_lease();
}

// The first writer's revoke never landed. While it waits for the head
// read that settles its batch, a second writer revokes the same binding.
// Both would leave the binding absent. Only the receipt identifies the batch.
#[tokio::test(start_paused = true)]
async fn a_delayed_revoke_probe_cannot_claim_another_writers_receipt() {
    let (host, realm, store) = bound_mob().await;
    let probe = Arc::new(tokio::sync::Barrier::new(2));
    {
        let mut faults = host.faults.lock().unwrap();
        faults.indeterminate_without_apply = 1;
        faults.load_head_gate = Some(Arc::clone(&probe));
    }
    let first = tokio::spawn(async move {
        store
            .revoke_mob_host_binding("mob", b"binding", b"first")
            .await
    });
    tokio::time::timeout(Duration::from_millis(500), probe.wait())
        .await
        .expect("the first writer reached its settlement read");
    stop_bound_writer(&host, &realm).await;
    let (successor, other) = open(&host).await;
    assert!(successor.fence() > realm.fence());
    assert!(
        other
            .revoke_mob_host_binding("mob", b"binding", b"second")
            .await
            .unwrap()
    );
    assert_eq!(other.load_mob_host_binding("mob").await.unwrap(), None);
    assert_eq!(
        other.load_mob_host_revocation("mob").await.unwrap(),
        Some(b"second".to_vec())
    );
    assert_eq!(
        host.commit_count(),
        2,
        "only the binding and second revoke landed"
    );
    probe.wait().await;
    let answer = first.await.unwrap();
    assert!(
        !matches!(answer, Ok(true)),
        "the first writer claimed a receipt the host never stored: {answer:?}"
    );
    assert_eq!(host.commit_count(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_revoke_can_settle_from_its_own_receipt_after_reply_loss() {
    let (host, _realm, store) = bound_mob().await;
    host.faults.lock().unwrap().indeterminate_after_apply = 1;
    assert!(
        store
            .revoke_mob_host_binding("mob", b"binding", b"first")
            .await
            .unwrap()
    );
    assert_eq!(
        store.load_mob_host_revocation("mob").await.unwrap(),
        Some(b"first".to_vec())
    );
    assert_eq!(host.commit_count(), 2);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RevokeListing {
    OriginalBinding,
    OurReceipt,
    ForeignDeletion,
}

// A failed probe leaves both scopes unsettled. The listing can show the
// original binding alone or our receipt alone. Only a different writer
// could remove the binding and leave no receipt.
async fn reacquire_after_an_unsettled_revoke(listing: RevokeListing) {
    let (host, realm, store) = bound_mob().await;
    {
        let mut faults = host.faults.lock().unwrap();
        if listing == RevokeListing::OurReceipt {
            faults.indeterminate_after_apply = 1;
        } else {
            faults.indeterminate_without_apply = 1;
        }
        faults.load_head_unavailable = 1;
    }
    let answer = store
        .revoke_mob_host_binding("mob", b"binding", b"first")
        .await;
    assert!(matches!(
        answer,
        Err(RuntimeStoreError::UnsettledPastRetryBudget { .. })
    ));
    let token = realm.fence();
    stop_bound_writer(&host, &realm).await;
    if listing == RevokeListing::ForeignDeletion {
        {
            let (successor, other) = open(&host).await;
            assert!(successor.fence() > token);
            assert!(
                other
                    .delete_mob_host_binding("mob", b"binding")
                    .await
                    .unwrap()
            );
        }
        host.expire_lease();
        assert!(host.scopes_of(ScopeKind::Record).is_empty());
    }
    let commits = host.commit_count();
    let result = realm.ensure_lease().await;
    assert_eq!(
        host.commit_count(),
        commits,
        "the old revoke was never retried"
    );
    if listing == RevokeListing::ForeignDeletion {
        assert!(
            realm.realm_poisoned().is_some(),
            "a revoke cannot remove the binding without writing its receipt: {result:?}"
        );
        assert!(!realm.lease_is_live());
        assert!(matches!(result, Err(SpiError::RealmPoisoned(_))));
    } else {
        result.unwrap();
        assert!(realm.lease_is_live());
        assert!(realm.fence() > token);
    }
}

#[tokio::test(start_paused = true)]
async fn an_unsettled_revoke_cannot_hide_a_foreign_binding_deletion() {
    reacquire_after_an_unsettled_revoke(RevokeListing::ForeignDeletion).await;
}

#[tokio::test(start_paused = true)]
async fn an_unsettled_revoke_allows_the_original_binding_on_reacquire() {
    reacquire_after_an_unsettled_revoke(RevokeListing::OriginalBinding).await;
}

#[tokio::test(start_paused = true)]
async fn an_unsettled_revoke_allows_its_own_receipt_on_reacquire() {
    reacquire_after_an_unsettled_revoke(RevokeListing::OurReceipt).await;
}

// Absence can settle a deletion on its own while the writer still owns
// the window. After another writer takes over, absence has no author.
#[tokio::test(start_paused = true)]
async fn delete_only_probe_settles_a_lost_reply_in_the_same_window() {
    let (host, realm, store) = bound_mob().await;
    host.faults.lock().unwrap().indeterminate_after_apply = 1;
    assert!(
        store
            .delete_mob_host_binding("mob", b"binding")
            .await
            .unwrap()
    );
    assert!(realm.lease_is_live());
    assert_eq!(host.commit_count(), 2);
    assert_eq!(store.load_mob_host_binding("mob").await.unwrap(), None);
}

#[tokio::test(start_paused = true)]
async fn delete_only_probe_cannot_claim_a_later_writers_delete() {
    let (host, realm, store) = bound_mob().await;
    let probe = Arc::new(tokio::sync::Barrier::new(2));
    {
        let mut faults = host.faults.lock().unwrap();
        faults.indeterminate_without_apply = 1;
        faults.load_head_gate = Some(Arc::clone(&probe));
    }
    let first = tokio::spawn(async move { store.delete_mob_host_binding("mob", b"binding").await });
    tokio::time::timeout(Duration::from_millis(500), probe.wait())
        .await
        .expect("deletion reached its settlement read");
    stop_bound_writer(&host, &realm).await;
    let (successor, other) = open(&host).await;
    assert!(successor.fence() > realm.fence());
    assert!(
        other
            .delete_mob_host_binding("mob", b"binding")
            .await
            .unwrap()
    );
    probe.wait().await;
    let answer = first.await.unwrap();
    assert!(
        matches!(
            answer,
            Err(RuntimeStoreError::UnsettledPastRetryBudget { .. })
        ),
        "a deletion by the successor did not settle the earlier call: {answer:?}"
    );
    assert_eq!(host.commit_count(), 2);
}
