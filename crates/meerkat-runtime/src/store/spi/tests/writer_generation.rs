//! Writer generations of a runtime in the host store adapter.
//!
//! The adapter keeps a writer generation per runtime scope, in memory only.
//! A handle on the store can be stamped with the generation a runtime's
//! scope has when the handle is made: by opening a generation, which a
//! caller does before it builds a registration from the store, or by taking
//! a view. Opening a generation does not advance it: two registrations of a
//! runtime built one after the other hold the same generation, and both
//! write. A generation advances only when the scope is recovered, and from
//! then on the adapter refuses every call that names the runtime through a
//! handle stamped before, whoever holds it and whenever it wakes. A call for
//! another runtime through the same handle, and a call through the store
//! itself, are served as before.
//!
//! The rows here are about the stamp alone, so they advance a generation
//! with the adapter's test-support call, which does what a recovery does to
//! the generation and nothing else. The recovery itself has its rows in
//! `scope_recovery`.
//!
//! The rows run on tokio's paused clock, which is the realm's clock.

use crate::store::InputStateRow;
use crate::store::spi::RUNTIME_FAMILY;

use super::held_save_reads::{COMMITTED_READS, committed_session};
use super::*;

/// The runtime whose generation the rows stamp.
fn runtime() -> LogicalRuntimeId {
    LogicalRuntimeId::new("generations")
}

/// Another runtime of the same realm.
fn neighbour() -> LogicalRuntimeId {
    LogicalRuntimeId::new("neighbour")
}

/// A renew every second and a lease of three: the writer's window is 2 s.
pub(super) fn fast_host() -> Arc<TestHost> {
    let timing = FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(3)).unwrap();
    Arc::new(TestHost::with_timing(timing))
}

/// Write one input state for `runtime_id` through `opened` while every renew
/// fails and no answer settles the batch: the store answers the batch's
/// first attempt `Indeterminate`, having applied it, when `applied`, and
/// `Unavailable` to every other attempt and every head read. Checks that the
/// settle stopped at the fence window with the outcome unknown, that the
/// store holds the batch only when it applied it, and that the runtime's
/// scope alone is poisoned while the realm keeps its fence. Then the store
/// answers again. Returns the input the write carried.
pub(super) async fn interrupt_a_write(
    host: &TestHost,
    opened: &(Arc<SpiRealm>, SpiRuntimeStore),
    runtime_id: &LogicalRuntimeId,
    applied: bool,
) -> InputId {
    let before = host.commit_count();
    {
        let mut faults = host.faults.lock().unwrap();
        faults.renew_unavailable = 1000;
        if applied {
            faults.indeterminate_after_apply = 1;
            faults.landed_retry_unavailable = 1000;
        } else {
            faults.unavailable = 1000;
        }
        faults.load_head_unavailable = 1000;
    }
    let input = InputId::new();
    let written = opened
        .1
        .persist_input_state(
            runtime_id,
            &persistable(StoredInputState::new_accepted(input.clone())),
        )
        .await;
    assert!(
        matches!(
            written,
            Err(RuntimeStoreError::UnsettledAtFenceWindow { .. })
        ),
        "the settle stopped at the fence window, its outcome unknown: {written:?}"
    );
    assert_eq!(
        host.commit_count(),
        before + u64::from(applied),
        "the store holds the batch only when it applied it"
    );
    let poisoned = opened.0.poisoned_scopes();
    assert!(
        matches!(poisoned.as_slice(),
            [scope] if scope.id.to_string() == format!("rt:{}", runtime_id.0)),
        "the runtime's scope alone is poisoned: {poisoned:?}"
    );
    assert!(
        opened.0.realm_poisoned().is_none(),
        "the realm keeps its fence: {:?}",
        opened.0.realm_poisoned()
    );
    // The store answers again.
    {
        let mut faults = host.faults.lock().unwrap();
        faults.renew_unavailable = 0;
        faults.landed_retry_unavailable = 0;
        faults.unavailable = 0;
        faults.load_head_unavailable = 0;
    }
    input
}

/// A handle stamped with `runtime_id`'s generation, as a caller that builds
/// a registration takes it.
pub(super) async fn open_generation(
    store: &SpiRuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Arc<dyn RuntimeStore> {
    store
        .open_runtime_generation(runtime_id)
        .await
        .expect("a usable scope opens a generation")
        .expect("the host store adapter keeps writer generations")
}

/// Advance `runtime_id`'s generation as a recovery of its scope does.
async fn recovered(store: &SpiRuntimeStore, runtime_id: &LogicalRuntimeId) {
    store
        .advance_runtime_generation_for_test(runtime_id)
        .await
        .expect("a usable scope's generation advances");
}

/// Write one accepted input for `runtime_id` through `handle`.
pub(super) async fn write_input(
    handle: &dyn RuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Result<InputId, RuntimeStoreError> {
    let input = InputId::new();
    handle
        .persist_input_state(
            runtime_id,
            &persistable(StoredInputState::new_accepted(input.clone())),
        )
        .await
        .map(|()| input)
}

/// The inputs the store holds for `runtime_id`, read through `handle`, in
/// the order of their text.
pub(super) async fn inputs_of(
    handle: &dyn RuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Result<Vec<String>, RuntimeStoreError> {
    let mut inputs: Vec<String> = handle
        .load_input_states(runtime_id)
        .await?
        .into_iter()
        .filter_map(|row| match row {
            InputStateRow::Decoded(stored) => Some(stored.state.input_id.to_string()),
            _ => None,
        })
        .collect();
    inputs.sort();
    Ok(inputs)
}

/// `inputs` as [`inputs_of`] answers them.
pub(super) fn sorted(inputs: &[&InputId]) -> Vec<String> {
    let mut inputs: Vec<String> = inputs.iter().map(ToString::to_string).collect();
    inputs.sort();
    inputs
}

/// Whether `answer` is the typed refusal of a scope.
pub(super) fn refused(answer: &Result<impl std::fmt::Debug, RuntimeStoreError>) -> bool {
    matches!(answer, Err(RuntimeStoreError::ScopeRefused { .. }))
}

/// The reads of a session's committed state (the ones the adapter answers
/// from the session's committed view, [`COMMITTED_READS`]) that `handle`
/// does not refuse for `runtime_id`, by name.
async fn committed_reads_not_refused(
    handle: &dyn RuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Vec<&'static str> {
    let mut answered = Vec::new();
    for name in COMMITTED_READS {
        let was_refused = match name {
            "load_committed_whole_blob_bytes" => refused(
                &handle
                    .session_authority_ops()
                    .load_committed_whole_blob_bytes(runtime_id)
                    .await,
            ),
            "load_committed_whole_blob_snapshot" => {
                refused(&handle.load_committed_whole_blob_snapshot(runtime_id).await)
            }
            "load_machine_lifecycle_record" => {
                refused(&handle.load_machine_lifecycle_record(runtime_id).await)
            }
            "load_runtime_session_catalog_entry" => {
                refused(&handle.load_runtime_session_catalog_entry(runtime_id).await)
            }
            "load_session_boundary_authority" => {
                refused(&handle.load_session_boundary_authority(runtime_id).await)
            }
            "load_session_resume_observation" => {
                refused(&handle.load_session_resume_observation(runtime_id).await)
            }
            "load_whole_blob_store_authority" => {
                refused(&handle.load_whole_blob_store_authority(runtime_id).await)
            }
            "observe_machine_lifecycle" => {
                refused(&handle.observe_machine_lifecycle(runtime_id).await)
            }
            other => panic!("{other} is a read of the committed state this row does not make"),
        };
        if !was_refused {
            answered.push(name);
        }
    }
    answered
}

// A handle stamped before a recovery stops at the recovery. Once the
// generation advanced, every call that names the runtime through the earlier
// handle is refused, a write and a read alike, and nothing of the refused
// write is in the store. A handle stamped afterwards and the store itself
// are served.
#[tokio::test(start_paused = true)]
async fn a_handle_stamped_before_a_recovery_is_refused_after_it() {
    let host = fast_host();
    let (_realm, store) = open(&host).await;
    let earlier = open_generation(&store, &runtime()).await;
    let written_earlier = write_input(earlier.as_ref(), &runtime())
        .await
        .expect("the handle writes in its generation");

    recovered(&store, &runtime()).await;
    let stale_write = write_input(earlier.as_ref(), &runtime()).await;
    assert!(
        refused(&stale_write),
        "a write through the handle stamped before the recovery is refused: {stale_write:?}"
    );
    let stale_read = inputs_of(earlier.as_ref(), &runtime()).await;
    assert!(
        refused(&stale_read),
        "a read through the handle stamped before the recovery is refused: {stale_read:?}"
    );
    assert!(
        stale_write
            .as_ref()
            .is_err_and(|refusal| !refusal.is_poisoned_scope_refusal()),
        "no recovery lifts the stale handle's refusal of a write: {stale_write:?}"
    );
    assert!(
        stale_read
            .as_ref()
            .is_err_and(|refusal| !refusal.is_poisoned_scope_refusal()),
        "nor its refusal of a read: {stale_read:?}"
    );

    let later = open_generation(&store, &runtime()).await;
    let written_later = write_input(later.as_ref(), &runtime())
        .await
        .expect("a handle stamped after the recovery writes");
    assert_eq!(
        inputs_of(&store, &runtime())
            .await
            .expect("the store itself is served"),
        sorted(&[&written_earlier, &written_later]),
        "the store holds what each handle wrote in its own generation, and nothing of the \
         refused write"
    );
}

// The reads of a session's committed state stop at a recovery too. The
// adapter answers them from the session's committed view, without the
// session's scope, so the check every other call meets under the scope's
// lock is not on their way. A handle stamped before a recovery is refused
// each of them all the same, whether the session has a view or none, and a
// read that is refused publishes no view. The store itself and a handle
// stamped after the recovery are answered every one.
#[tokio::test(start_paused = true)]
async fn a_handle_stamped_before_a_recovery_is_refused_the_reads_of_the_committed_state() {
    let host = fast_host();
    let (_realm, store) = open(&host).await;
    let (_session, runtime_id, _base) = committed_session(&store).await;
    let earlier = open_generation(&store, &runtime_id).await;
    assert_eq!(
        committed_reads_not_refused(earlier.as_ref(), &runtime_id).await,
        COMMITTED_READS.to_vec(),
        "the handle reads the committed state in its generation"
    );

    recovered(&store, &runtime_id).await;
    assert!(
        store.has_committed_body_for_test(&runtime_id),
        "the session has a committed view that holds every one of the reads"
    );
    assert_eq!(
        committed_reads_not_refused(earlier.as_ref(), &runtime_id).await,
        Vec::<&str>::new(),
        "the session's committed view answered these reads to a handle stamped before the \
         recovery"
    );

    store.drop_committed_session_for_test(&runtime_id);
    assert_eq!(
        committed_reads_not_refused(earlier.as_ref(), &runtime_id).await,
        Vec::<&str>::new(),
        "a handle stamped before the recovery was answered these reads of a session that has \
         no committed view"
    );
    assert!(
        !store.has_committed_session_for_test(&runtime_id),
        "a read that is refused for its stamp publishes no view"
    );

    let later = open_generation(&store, &runtime_id).await;
    for (who, handle) in [
        ("the store itself", &store as &dyn RuntimeStore),
        ("a handle stamped after the recovery", later.as_ref()),
    ] {
        assert_eq!(
            committed_reads_not_refused(handle, &runtime_id).await,
            COMMITTED_READS.to_vec(),
            "{who} reads the committed state"
        );
    }
}

// Opening a generation again changes nothing: with no recovery between them,
// two registrations of a runtime hold the same generation. The handle the
// first one took still writes and reads after the second was opened, and so
// does a view taken before it.
#[tokio::test(start_paused = true)]
async fn opening_a_generation_again_refuses_no_earlier_handle() {
    let host = fast_host();
    let (_realm, store) = open(&host).await;
    let first = open_generation(&store, &runtime()).await;
    let view = store
        .runtime_generation_view(&runtime())
        .expect("the host store adapter keeps writer generations");
    let second = open_generation(&store, &runtime()).await;

    let by_first = write_input(first.as_ref(), &runtime())
        .await
        .expect("the first handle writes after the second was opened");
    let by_view = write_input(view.as_ref(), &runtime())
        .await
        .expect("a view taken before the second open writes after it");
    let by_second = write_input(second.as_ref(), &runtime())
        .await
        .expect("the second handle writes");
    assert_eq!(
        inputs_of(first.as_ref(), &runtime())
            .await
            .expect("the first handle reads after the second was opened"),
        sorted(&[&by_first, &by_view, &by_second]),
        "all three wrote: no generation advanced"
    );
    assert!(
        !first.refuses_runtime_until_reopen(&runtime()),
        "the first handle does not answer that the runtime is refused"
    );
}

// A stamp names one runtime. A call for another runtime through a handle
// stamped before a recovery is served as through the store itself.
#[tokio::test(start_paused = true)]
async fn a_stale_handle_still_serves_another_runtime() {
    let host = fast_host();
    let (_realm, store) = open(&host).await;
    let earlier = open_generation(&store, &runtime()).await;
    recovered(&store, &runtime()).await;

    let written = write_input(earlier.as_ref(), &neighbour())
        .await
        .expect("a call for another runtime passes a stale handle");
    assert_eq!(
        inputs_of(earlier.as_ref(), &neighbour())
            .await
            .expect("and so does its read"),
        sorted(&[&written]),
        "the neighbour's input is in the store"
    );
}

// A view is a handle at the current generation, taken without the scope's
// lock. It writes until the generation advances and is refused from then
// on; a view taken afterwards writes.
#[tokio::test(start_paused = true)]
async fn a_view_taken_before_a_recovery_is_refused_after_it() {
    let host = fast_host();
    let (_realm, store) = open(&host).await;
    let before = store
        .runtime_generation_view(&runtime())
        .expect("the host store adapter keeps writer generations");
    write_input(before.as_ref(), &runtime())
        .await
        .expect("a view of the current generation writes");

    recovered(&store, &runtime()).await;
    let stale = write_input(before.as_ref(), &runtime()).await;
    assert!(
        refused(&stale),
        "a view taken before the recovery is refused after it: {stale:?}"
    );
    let after = store
        .runtime_generation_view(&runtime())
        .expect("a view of the new generation");
    write_input(after.as_ref(), &runtime())
        .await
        .expect("a view taken after the recovery writes");
}

// A holder of a stale handle is told what it would be told on a refused
// scope: the store refuses the runtime for it, so nothing it still writes
// lands. The store itself and a handle stamped after the recovery answer
// that they do not.
#[tokio::test(start_paused = true)]
async fn a_stale_handle_answers_that_the_runtime_is_refused() {
    let host = fast_host();
    let (_realm, store) = open(&host).await;
    let earlier = open_generation(&store, &runtime()).await;
    assert!(
        !earlier.refuses_runtime_until_reopen(&runtime()),
        "a handle of the current generation is not refused"
    );
    recovered(&store, &runtime()).await;
    let later = open_generation(&store, &runtime()).await;
    assert!(
        earlier.refuses_runtime_until_reopen(&runtime()),
        "the handle stamped before the recovery answers that the runtime is refused"
    );
    assert!(
        !later.refuses_runtime_until_reopen(&runtime()),
        "the handle stamped after it does not"
    );
    assert!(
        !store.refuses_runtime_until_reopen(&runtime()),
        "nor does the store itself"
    );
    assert!(
        !earlier.refuses_runtime_until_reopen(&neighbour()),
        "a stale handle refuses its own runtime only"
    );
}

// A stale handle's refusal says what refuses it. The scope it names is
// served: it was recovered, which is why the handle is refused. So the text
// names the later writer generation, and neither a poison nor a recovery
// that would lift it. A read and a write are told the same.
#[test]
fn a_stale_handles_refusal_names_the_later_generation_and_no_poison() {
    let stale = SpiError::StaleGeneration {
        scope: "rt:unsettled".to_string(),
        held: 1,
        current: 2,
    };
    for refusal in [stale.clone().into_read(), stale.into_write()] {
        assert!(refusal.is_refused_until_reopen(), "{refusal:?}");
        assert_eq!(
            refusal.to_string(),
            "Store refused through a handle of an earlier writer generation: host store scope \
             rt:unsettled is written by a later writer generation: the handle holds generation \
             1 and the scope is at 2"
        );
    }
}

// What a caller that remembers a refusal may conclude from it. Only the
// refusal of poisoned scopes alone can end without a reopen: the adapter
// recovers such a scope once its writer holds its fence again. A refusal
// that names a quarantined scope needs the repair and the reopen whatever
// else it names, a stale handle's is never lifted for that handle, a lost
// realm's lasts until the reopen, and no other error is the refusal of a
// scope. A read and a write are told the same.
#[test]
fn only_the_refusal_of_poisoned_scopes_alone_can_end_without_a_reopen() {
    use crate::store::spi::{PoisonedScope, QuarantinedScope};

    let poisoned = |key: &str| PoisonedScope {
        id: ScopeId::new(TEST_FAMILY, key),
        cause: "its batch failed".to_string(),
    };
    let quarantined = |key: &str| QuarantinedScope {
        scope: format!("tst:{key}"),
        names: vec![format!("tst/{key}")],
        cause: "two batches hold version 3".to_string(),
    };
    let both = |error: SpiError| [error.clone().into_read(), error.into_write()];

    let ends_without_a_reopen = [
        SpiError::ScopePoisoned {
            scope: "rt:unsettled".to_string(),
            cause: "its batch failed".to_string(),
        },
        SpiError::ScopesPoisoned {
            scopes: vec![poisoned("first"), poisoned("second")],
        },
    ];
    for refusal in ends_without_a_reopen.into_iter().flat_map(both) {
        assert!(refusal.is_refused_until_reopen(), "{refusal:?}");
        assert!(refusal.is_poisoned_scope_refusal(), "{refusal:?}");
    }

    let no_recovery_lifts = [
        SpiError::ScopeQuarantined {
            scope: "rt:conflicted".to_string(),
            cause: "two batches hold version 3".to_string(),
        },
        SpiError::ScopesQuarantined {
            quarantined: vec![quarantined("conflicted")],
            poisoned: vec![poisoned("first")],
        },
        SpiError::StaleGeneration {
            scope: "rt:unsettled".to_string(),
            held: 1,
            current: 2,
        },
        SpiError::RealmPoisoned("another writer holds the fence".to_string()),
    ];
    for refusal in no_recovery_lifts.into_iter().flat_map(both) {
        assert!(refusal.is_refused_until_reopen(), "{refusal:?}");
        assert!(!refusal.is_poisoned_scope_refusal(), "{refusal:?}");
    }

    let no_refusal = [
        SpiError::Host(HostStoreError::Unavailable("the store is out".to_string())),
        SpiError::Corrupt("a row does not decode".to_string()),
        SpiError::LeaseLapsed("no renew answered".to_string()),
        SpiError::UnsettledPastRetryBudget {
            attempts: 3,
            last: HostStoreError::Unavailable("the store is out".to_string()),
        },
    ];
    for answer in no_refusal.into_iter().flat_map(both) {
        assert!(!answer.is_refused_until_reopen(), "{answer:?}");
        assert!(!answer.is_poisoned_scope_refusal(), "{answer:?}");
    }

    // A refusal that names no scope reads as its text does: as a poisoned
    // scope's.
    let unnamed = RuntimeStoreError::ScopeRefused { scopes: Vec::new() };
    assert_eq!(
        unnamed.to_string(),
        "Store refused until the scope is recovered or the host store realm is reopened: a host \
         store scope is poisoned"
    );
    assert!(unnamed.is_poisoned_scope_refusal(), "{unnamed:?}");
}

// While its writer is stopped, opening a generation recovers nothing: on a
// scope the store refuses, the open is refused as every other call for that
// runtime is, and the scope stays poisoned.
#[tokio::test(start_paused = true)]
async fn opening_a_generation_on_a_poisoned_scope_is_refused() {
    let host = fast_host();
    let opened = open(&host).await;
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    let (realm, store) = opened;
    assert!(
        !realm.lease_is_live(),
        "the writer is stopped: its renews failed while the batch was out"
    );

    let answer = store
        .open_runtime_generation(&runtime())
        .await
        .map(|handle| handle.is_some());
    assert!(
        refused(&answer),
        "a poisoned scope opens no generation: {answer:?}"
    );
    assert!(
        answer
            .as_ref()
            .is_err_and(RuntimeStoreError::is_poisoned_scope_refusal),
        "the refusal names a poisoned scope alone, so it can end without a reopen: {answer:?}"
    );
    assert_eq!(realm.poisoned_scopes().len(), 1, "the scope stays poisoned");
    assert!(
        store.runtime_generation_view(&runtime()).is_some(),
        "a view can still be taken; its calls are refused with the scope's"
    );
}

// A read can start while its stamp is current, lose the CPU, and take
// the view published after recovery. It must check the generation that
// served that view even when both generations have the same status.
#[tokio::test(start_paused = true)]
async fn a_reader_losing_its_generation_while_taking_the_view_is_refused() {
    let host = fast_host();
    let (realm, store) = open(&host).await;
    let (_session, id, _base) = committed_session(&store).await;
    let old = open_generation(&store, &id).await;
    let before = old.load_machine_lifecycle_record(&id).await.unwrap();
    assert!(store.has_committed_session_for_test(&id));
    let scope = ScopeId::new(RUNTIME_FAMILY, id.0.clone());
    let generation = realm.generation_of(&scope);
    realm.advance_at_next_view_for_test(scope.clone());

    let crossed = old.load_machine_lifecycle_record(&id).await;
    assert_eq!(realm.generation_of(&scope), generation + 1);
    assert!(
        refused(&crossed),
        "old handle read the successor's view: {crossed:?}"
    );
    let fresh = open_generation(&store, &id).await;
    assert_eq!(
        fresh.load_machine_lifecycle_record(&id).await.unwrap(),
        before
    );
}

// A stamped handle can still work on other runtimes. Asking it for a
// new view must not discard the generation of a runtime it already names.
#[tokio::test(start_paused = true)]
async fn a_stale_writer_cannot_refresh_itself_with_a_nested_view() {
    let host = fast_host();
    let (_realm, store) = open(&host).await;
    let old = open_generation(&store, &runtime()).await;
    recovered(&store, &runtime()).await;
    let nested = old.runtime_generation_view(&runtime()).unwrap();

    let result = write_input(nested.as_ref(), &runtime()).await;
    assert!(
        refused(&result),
        "nested view escaped the old stamp: {result:?}"
    );
    assert!(inputs_of(&store, &runtime()).await.unwrap().is_empty());
    assert!(nested.refuses_runtime_until_reopen(&runtime()));
    let current = store.runtime_generation_view(&runtime()).unwrap();
    write_input(current.as_ref(), &runtime()).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_second_runtime_never_erases_the_first_writers_generation() {
    let host = fast_host();
    let (_realm, store) = open(&host).await;
    let old = open_generation(&store, &runtime()).await;
    let other = old
        .open_runtime_generation(&neighbour())
        .await
        .unwrap()
        .unwrap();
    let view = old.runtime_generation_view(&neighbour()).unwrap();

    recovered(&store, &runtime()).await;
    for nested in [&other, &view] {
        let result = write_input(nested.as_ref(), &runtime()).await;
        assert!(
            refused(&result),
            "a different id erased the first stamp: {result:?}"
        );
        write_input(nested.as_ref(), &neighbour()).await.unwrap();
    }
    assert!(inputs_of(&store, &runtime()).await.unwrap().is_empty());
    recovered(&store, &neighbour()).await;
    for nested in [&other, &view] {
        assert!(refused(&write_input(nested.as_ref(), &neighbour()).await));
    }
    write_input(old.as_ref(), &neighbour()).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_stale_reader_cannot_report_its_runtime_free_of_recovery_work() {
    let host = fast_host();
    let (_realm, store) = open(&host).await;
    let old = open_generation(&store, &runtime()).await;
    assert!(!old.runtime_holds_recovery_work(&runtime()).await.unwrap());
    recovered(&store, &runtime()).await;

    let result = old.runtime_holds_recovery_work(&runtime()).await;
    assert!(
        refused(&result),
        "stale view returned the scan's answer: {result:?}"
    );
    assert!(!old.runtime_holds_recovery_work(&neighbour()).await.unwrap());
    assert!(!store.runtime_holds_recovery_work(&runtime()).await.unwrap());
}
