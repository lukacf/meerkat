//! A scope poisoned while its writer was interrupted is recovered in the
//! same process, by the next call that needs it.
//!
//! The store stops answering while a batch is with it: the batch's outcome
//! stays unknown, the writer's renews fail, and the self-fence window of the
//! token the batch carries closes. The settle stops there, typed
//! (`RuntimeStoreError::UnsettledAtFenceWindow`), and the scope the batch
//! touched is poisoned: the process may hold what the store does not. The
//! store then answers again, and the writer acquires its fence again with a
//! token above the batch's. From that acquire on the batch's outcome is
//! final: the store shows the batch, or never will.
//!
//! The scope still refuses every call until one of them recovers it. Any
//! call that needs the scope does: a read or a write through the store
//! itself, a listing that reads every runtime, and opening a generation of
//! the runtime (`RuntimeStore::open_runtime_generation`), which a caller
//! does before it builds a registration from the store. The adapter drops
//! what the process holds for the scope, takes what the store holds,
//! advances the scope's writer generation, and serves the call: the runtime
//! is served with the batch when it landed and with nothing of it when it
//! did not, nothing is written a second time, the runtime writes on, and
//! every handle stamped before the recovery is refused. A handle stamped
//! with a generation of the runtime recovers nothing by a call of its own:
//! its holder opens a generation again.
//!
//! A scope is recovered only while its writer holds the fence under a token
//! above the one the scope was poisoned under. Until then a batch in doubt
//! may still land, and the scope stays refused: while the writer is stopped,
//! and while a writer that never stopped goes on renewing the token the
//! batch carries. The rule is the same for every cause: a scope whose commit
//! the store refused outright stays refused under the token its writer still
//! holds, and is recovered once that writer acquired again. A scope the
//! store reports conflicted, a scope poisoned because an adapter rule was
//! broken, and every scope of a lost realm are not recovered at all.
//!
//! The rows run on tokio's paused clock, which is the realm's clock.

use meerkat_core::host_store::FenceToken;

use super::held_save_reads::{
    COMMITTED_READS, answer_of, committed_reads, committed_session, waited,
};
use super::writer_generation::{
    fast_host, inputs_of, interrupt_a_write, open_generation, refused, sorted, write_input,
};
use super::*;
use crate::store::spi::RUNTIME_FAMILY;

/// The runtime each row writes.
fn runtime() -> LogicalRuntimeId {
    LogicalRuntimeId::new("interrupted")
}

/// The scope of [`runtime`] in the adapter.
fn runtime_scope() -> ScopeId {
    ScopeId::new(RUNTIME_FAMILY, runtime().0.clone())
}

/// Wait, on the realm's clock, until the writer holds its fence under a
/// token above `held`: it stopped, or was stopped already, and acquired
/// again.
pub(super) async fn the_writer_is_back(realm: &SpiRealm, held: FenceToken) {
    for _ in 0..1000 {
        if realm.lease_is_live() && realm.fence() > held {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the writer acquires its fence again once the store answers");
}

/// Open a generation of `runtime_id`, which recovers its scope.
async fn recover_runtime(
    store: &SpiRuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Arc<dyn RuntimeStore> {
    store
        .open_runtime_generation(runtime_id)
        .await
        .expect("opening a generation recovers the scope once its writer is back")
        .expect("the host store adapter keeps writer generations")
}

/// Open a generation of [`runtime`], which recovers its scope.
async fn recover(store: &SpiRuntimeStore) -> Arc<dyn RuntimeStore> {
    recover_runtime(store, &runtime()).await
}

/// Open a generation of [`runtime`] where a row expects a refusal that is
/// decided before anything is asked of the store: whether the store answered
/// a handle, or its error. Such a refusal makes no store call, a read or a
/// commit, as every other call on a refused scope makes none.
async fn opened_generation(
    host: &TestHost,
    store: &SpiRuntimeStore,
) -> Result<bool, RuntimeStoreError> {
    let calls = (host.read_count(), host.commit_count());
    let answer = store
        .open_runtime_generation(&runtime())
        .await
        .map(|handle| handle.is_some());
    if answer.is_err() {
        assert_eq!(
            (host.read_count(), host.commit_count()),
            calls,
            "the refused open made no store call"
        );
    }
    answer
}

/// A write that gives a runtime an entry every open reads (an entry pinned
/// in the head of the runtime's scope) where the runtime had none.
#[derive(Clone, Copy, Debug)]
enum FirstEntry {
    /// The session's first snapshot, which brings its catalog entry.
    Snapshot,
    /// The runtime's first lifecycle.
    Lifecycle,
    /// The runtime's first delivery authority.
    DeliveryAuthority,
}

impl FirstEntry {
    /// The entry's key in the image the process holds for a runtime.
    fn key(self) -> &'static str {
        match self {
            Self::Snapshot => "cat",
            Self::Lifecycle => "lc",
            Self::DeliveryAuthority => "rda",
        }
    }

    /// Make the write for `session`'s runtime through `store`.
    async fn write(
        self,
        store: &dyn RuntimeStore,
        session: &meerkat_core::Session,
    ) -> Result<(), RuntimeStoreError> {
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        match self {
            Self::Snapshot => {
                store
                    .commit_session_snapshot(
                        &runtime_id,
                        crate::store::SerializedSessionSnapshot {
                            session_snapshot: serde_json::to_vec(session).unwrap().into(),
                        },
                    )
                    .await
            }
            Self::Lifecycle => {
                store
                    .commit_machine_lifecycle(&runtime_id, idle_lifecycle(&runtime_id), &[])
                    .await
            }
            Self::DeliveryAuthority => store
                .compare_and_swap_runtime_delivery_authority(
                    &runtime_id,
                    None,
                    RuntimeDeliveryAuthorityRecord::from_parts(1, br#"{"state":1}"#.to_vec()),
                    Some(delivery_record(1)),
                )
                .await
                .map(|_| ()),
        }
    }
}

/// A session of one message, and its runtime.
fn a_session() -> (meerkat_core::Session, LogicalRuntimeId) {
    use meerkat_core::types::{Message, UserMessage};
    let mut session = meerkat_core::Session::new();
    session.push(Message::User(UserMessage::text("hello".to_string())));
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    (session, runtime_id)
}

/// The store's listing of its sessions, as a surface asks for it.
async fn sessions_listed(
    store: &SpiRuntimeStore,
) -> Result<Vec<crate::store::RuntimeSessionCatalogEntry>, RuntimeStoreError> {
    RuntimeStore::list_runtime_session_catalog_entries(
        store,
        meerkat_core::SessionFilter::default(),
    )
    .await
}

/// Open a realm over `host` whose commits give up after half a second, and
/// write one input state for [`runtime`] while the store applies the batch,
/// answers that its outcome is unknown, and from then on answers
/// `Unavailable` to every retry and every head read. The renews go on
/// succeeding, so the settle ends at its retry budget, typed
/// (`RuntimeStoreError::UnsettledPastRetryBudget`), with the writer live
/// under the token the batch carries. Then the store answers again. Returns
/// the realm and store, and the input the write carried.
async fn in_doubt_under_a_live_writer(
    host: &Arc<TestHost>,
) -> ((Arc<SpiRealm>, SpiRuntimeStore), InputId) {
    let realm = SpiRealm::open(
        Arc::clone(host) as _,
        SpiRealmConfig {
            commit_retry_budget: Duration::from_millis(500),
            ..SpiRealmConfig::default()
        },
    )
    .await
    .expect("realm opens");
    let store = SpiRuntimeStore::open(Arc::clone(&realm))
        .await
        .expect("store opens");
    let token = realm.fence();
    {
        let mut faults = host.faults.lock().unwrap();
        faults.indeterminate_after_apply = 1;
        faults.landed_retry_unavailable = 1000;
        faults.load_head_unavailable = 1000;
    }
    let input = InputId::new();
    let written = store
        .persist_input_state(
            &runtime(),
            &persistable(StoredInputState::new_accepted(input.clone())),
        )
        .await;
    assert!(
        matches!(
            written,
            Err(RuntimeStoreError::UnsettledPastRetryBudget { .. })
        ),
        "the settle ended at its retry budget, its outcome unknown: {written:?}"
    );
    {
        let mut faults = host.faults.lock().unwrap();
        faults.landed_retry_unavailable = 0;
        faults.load_head_unavailable = 0;
    }
    assert!(
        realm.lease_is_live() && realm.fence() == token,
        "the writer never stopped: it holds the token the batch carries"
    );
    ((realm, store), input)
}

/// Write one input state for [`runtime`] through `opened` while the store
/// answers the batch `Conflict` and applies nothing. The commit is refused
/// after the process's memory changed, so the runtime's scope is poisoned,
/// and the writer, which never stopped, holds the token the refused batch
/// carried. Returns the input the refused write carried.
async fn refused_under_a_live_writer(
    host: &TestHost,
    opened: &(Arc<SpiRealm>, SpiRuntimeStore),
) -> InputId {
    let token = opened.0.fence();
    let commits = host.commit_count();
    host.faults.lock().unwrap().conflict = 1;
    let input = InputId::new();
    let written = opened
        .1
        .persist_input_state(
            &runtime(),
            &persistable(StoredInputState::new_accepted(input.clone())),
        )
        .await;
    assert!(
        written.is_err(),
        "the store refused the commit: {written:?}"
    );
    assert_eq!(
        host.commit_count(),
        commits,
        "the store applied nothing of the refused batch"
    );
    assert!(
        opened.0.scope_poisoned(&runtime_scope()) && opened.0.poisoned_scopes().len() == 1,
        "the runtime's scope alone is poisoned: {:?}",
        opened.0.poisoned_scopes()
    );
    assert!(
        opened.0.lease_is_live() && opened.0.fence() == token,
        "the writer never stopped: it holds the token the refused batch carried"
    );
    input
}

// The store applied the batch before the writer was interrupted. Once the
// writer holds its fence again the batch's outcome is final, and opening a
// generation recovers the scope: the handle it answers serves the runtime
// with the input the batch carried, written once, beside what landed before;
// the store itself no longer refuses the runtime; the handle a registration
// took before the interruption and a view taken before the recovery are
// refused, a read and a write alike; and the runtime writes on. Before, the
// scope refused every call until the realm was reopened.
#[tokio::test(start_paused = true)]
async fn a_batch_that_landed_before_the_interruption_is_recovered_when_a_generation_is_opened() {
    let host = fast_host();
    let opened = open(&host).await;
    let registered = open_generation(&opened.1, &runtime()).await;
    let earlier = write_input(registered.as_ref(), &runtime())
        .await
        .expect("a write before the interruption lands");
    let landed = interrupt_a_write(&host, &opened, &runtime(), true).await;
    let commits = host.commit_count();
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let view = opened
        .1
        .runtime_generation_view(&runtime())
        .expect("the host store adapter keeps writer generations");

    let recovered = recover(&opened.1).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&earlier, &landed]),
        "the recovered scope holds what the store holds: the batch it applied, once"
    );
    assert_eq!(host.commit_count(), commits, "nothing was written again");
    assert!(
        opened.0.poisoned_scopes().is_empty(),
        "no scope stays poisoned: {:?}",
        opened.0.poisoned_scopes()
    );
    assert!(
        !opened.1.refuses_runtime_until_reopen(&runtime()),
        "the store no longer refuses the runtime"
    );
    assert_eq!(
        inputs_of(&opened.1, &runtime())
            .await
            .expect("the store itself serves the runtime again"),
        sorted(&[&earlier, &landed]),
        "the store itself reads what the recovered handle reads"
    );
    for (stale, holder) in [
        (
            &registered,
            "the handle a registration took before the interruption",
        ),
        (&view, "a view taken before the recovery"),
    ] {
        let read = inputs_of(stale.as_ref(), &runtime()).await;
        assert!(
            refused(&read),
            "{holder} is refused after the recovery, a read: {read:?}"
        );
        let written = write_input(stale.as_ref(), &runtime()).await;
        assert!(
            refused(&written),
            "{holder} is refused after the recovery, a write: {written:?}"
        );
    }
    let later = write_input(recovered.as_ref(), &runtime())
        .await
        .expect("the runtime writes on");
    drop((registered, view, recovered));
    let reopened = reopen(&host, opened).await;
    assert_eq!(
        inputs_of(&reopened.1, &runtime())
            .await
            .expect("a reopened realm serves the runtime"),
        sorted(&[&earlier, &landed, &later]),
        "the store holds each input once"
    );
}

// The store applied nothing before the writer was interrupted. While the
// writer is stopped it proves nothing about the store, and the scope opens
// no generation. Once the writer holds its fence again the batch can no
// longer land, and opening a generation recovers the scope: the runtime is
// served with what landed before and nothing of the batch, nothing is
// written in the batch's place, and the runtime writes again. Before, the
// scope refused every call until the realm was reopened.
#[tokio::test(start_paused = true)]
async fn a_batch_that_never_landed_before_the_interruption_is_dropped_when_a_generation_is_opened()
{
    let host = fast_host();
    let opened = open(&host).await;
    let earlier = write_input(&opened.1, &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    let commits = host.commit_count();

    assert!(
        !opened.0.lease_is_live(),
        "the interrupted writer is stopped"
    );
    let stopped = opened_generation(&host, &opened.1).await;
    assert!(
        refused(&stopped),
        "the scope of a stopped writer opens no generation: {stopped:?}"
    );
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );

    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let recovered = recover(&opened.1).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&earlier]),
        "the recovered scope holds what the store holds: nothing of the batch"
    );
    assert_eq!(
        host.commit_count(),
        commits,
        "nothing was written in the batch's place"
    );
    assert!(
        opened.0.poisoned_scopes().is_empty(),
        "no scope stays poisoned: {:?}",
        opened.0.poisoned_scopes()
    );
    assert!(
        !opened.1.refuses_runtime_until_reopen(&runtime()),
        "the store no longer refuses the runtime"
    );
    let later = write_input(recovered.as_ref(), &runtime())
        .await
        .expect("the runtime writes again");
    drop(recovered);
    let reopened = reopen(&host, opened).await;
    assert_eq!(
        inputs_of(&reopened.1, &runtime())
            .await
            .expect("a reopened realm serves the runtime"),
        sorted(&[&earlier, &later]),
        "the store holds the earlier and the later input, and nothing of the batch"
    );
}

// A batch whose outcome stayed unknown while its writer never stopped is in
// doubt for as long as the writer holds the token the batch carries: the
// store may still apply it. Opening a generation recovers nothing then,
// however long the writer goes on renewing that token.
#[tokio::test(start_paused = true)]
async fn a_batch_in_doubt_under_the_token_its_writer_still_holds_is_not_recovered() {
    let host = fast_host();
    let (opened, _input) = in_doubt_under_a_live_writer(&host).await;
    let token = opened.0.fence();

    let at_once = opened_generation(&host, &opened.1).await;
    assert!(
        refused(&at_once),
        "the scope opens no generation under the batch's token: {at_once:?}"
    );
    // Three renews later the writer holds the same token.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        opened.0.lease_is_live() && opened.0.fence() == token,
        "the writer renewed the token the batch carries"
    );
    let later = opened_generation(&host, &opened.1).await;
    assert!(
        refused(&later),
        "nor after the writer renewed that token: {later:?}"
    );
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );
    assert!(
        opened.1.refuses_runtime_until_reopen(&runtime()),
        "the store goes on refusing the runtime"
    );
}

// The twin of the row above, on the boundary: the same batch once its writer
// stopped and acquired again. The writer holds the next token, the batch
// carries one the store no longer accepts, so its outcome is final, and
// opening a generation recovers the scope with the batch the store applied.
#[tokio::test(start_paused = true)]
async fn a_batch_in_doubt_past_its_retry_budget_is_recovered_after_the_writers_next_acquire() {
    let host = fast_host();
    let (opened, input) = in_doubt_under_a_live_writer(&host).await;
    let commits = host.commit_count();
    let token = opened.0.fence();
    // One renew fails: the writer stops, and its next tick acquires again.
    host.faults.lock().unwrap().renew_unavailable = 1;
    the_writer_is_back(&opened.0, token).await;
    assert_eq!(
        opened.0.fence().get(),
        token.get() + 1,
        "the writer holds the next token: it acquired once since the poison"
    );

    let recovered = recover(&opened.1).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&input]),
        "the recovered scope holds the batch the store applied, once"
    );
    assert_eq!(host.commit_count(), commits, "nothing was written again");
    assert!(
        opened.0.poisoned_scopes().is_empty(),
        "no scope stays poisoned: {:?}",
        opened.0.poisoned_scopes()
    );
    write_input(recovered.as_ref(), &runtime())
        .await
        .expect("the runtime writes on");
}

// A commit the store refused outright, under a writer that never stopped:
// nothing of the batch can land, but the scope was poisoned under the token
// the writer still holds, and the rule is one for every cause. Opening a
// generation recovers nothing then, however long the writer goes on renewing
// that token.
#[tokio::test(start_paused = true)]
async fn a_commit_the_store_refused_under_the_token_its_writer_still_holds_is_not_recovered() {
    let host = fast_host();
    let opened = open(&host).await;
    refused_under_a_live_writer(&host, &opened).await;
    let token = opened.0.fence();

    let at_once = opened_generation(&host, &opened.1).await;
    assert!(
        refused(&at_once),
        "the scope opens no generation under the refused batch's token: {at_once:?}"
    );
    // Three renews later the writer holds the same token.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        opened.0.lease_is_live() && opened.0.fence() == token,
        "the writer renewed the token the refused batch carried"
    );
    let later = opened_generation(&host, &opened.1).await;
    assert!(
        refused(&later),
        "nor after the writer renewed that token: {later:?}"
    );
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );
    assert!(
        opened.1.refuses_runtime_until_reopen(&runtime()),
        "the store goes on refusing the runtime"
    );
}

// The twin of the row above, on the boundary: the same refused commit once
// its writer stopped and acquired again. Opening a generation recovers the
// scope with what landed before and nothing of the refused batch, nothing is
// written in the batch's place, and the runtime writes again.
#[tokio::test(start_paused = true)]
async fn a_commit_the_store_refused_is_dropped_after_the_writers_next_acquire() {
    let host = fast_host();
    let opened = open(&host).await;
    let landed = write_input(&opened.1, &runtime())
        .await
        .expect("an input lands before the refusal");
    refused_under_a_live_writer(&host, &opened).await;
    let commits = host.commit_count();
    let token = opened.0.fence();
    // One renew fails: the writer stops, and its next tick acquires again.
    host.faults.lock().unwrap().renew_unavailable = 1;
    the_writer_is_back(&opened.0, token).await;

    let recovered = recover(&opened.1).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&landed]),
        "the recovered scope holds what landed before and nothing of the refused batch"
    );
    assert_eq!(
        host.commit_count(),
        commits,
        "nothing was written in the refused batch's place"
    );
    assert!(
        opened.0.poisoned_scopes().is_empty(),
        "no scope stays poisoned: {:?}",
        opened.0.poisoned_scopes()
    );
    write_input(recovered.as_ref(), &runtime())
        .await
        .expect("the runtime writes again");
}

// A write that changed the process's memory and sent nothing: its writer
// stopped before the batch left, and no acquire resumed the writer within
// the write's retry budget. The scope is poisoned, for the process holds a
// change the store never got. Once the writer holds its fence again, opening
// a generation recovers the scope without that change, and the runtime
// writes again.
#[tokio::test(start_paused = true)]
async fn a_write_that_sent_nothing_before_its_writer_stopped_is_dropped_when_a_generation_is_opened()
 {
    let host = fast_host();
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let earlier = write_input(store.as_ref(), &runtime())
        .await
        .expect("a write before the interruption lands");
    // The write passes its lease checks and arms its scope. Then the writer
    // stops, and no acquire is granted.
    let parked = store.park_armed_calls_for_test().await;
    let call = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { write_input(store.as_ref(), &runtime()).await })
    };
    while store.parked_armed_calls_for_test().is_empty() {
        tokio::task::yield_now().await;
    }
    {
        let mut faults = host.faults.lock().unwrap();
        faults.renew_unavailable = 1;
        faults.acquire_unavailable = 1000;
    }
    while realm.lease_is_live() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let commits = host.commit_count();
    drop(parked);
    let written = call.await.unwrap();
    assert!(
        written.is_err(),
        "the write gave up waiting for its writer: {written:?}"
    );
    assert_eq!(
        host.commit_count(),
        commits,
        "nothing of the write was sent"
    );
    assert!(
        realm.scope_poisoned(&runtime_scope()),
        "the write's scope is poisoned"
    );
    // The store answers again.
    host.faults.lock().unwrap().acquire_unavailable = 0;
    the_writer_is_back(&realm, realm.fence()).await;

    let recovered = recover(&store).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&earlier]),
        "the recovered scope holds what the store holds: nothing of the write"
    );
    assert_eq!(
        host.commit_count(),
        commits,
        "nothing was written in the write's place"
    );
    assert!(
        realm.poisoned_scopes().is_empty(),
        "no scope stays poisoned: {:?}",
        realm.poisoned_scopes()
    );
    let later = write_input(recovered.as_ref(), &runtime())
        .await
        .expect("the runtime writes again");
    drop(recovered);
    let store = Arc::try_unwrap(store).expect("the write released the store");
    let reopened = reopen(&host, (realm, store)).await;
    assert_eq!(
        inputs_of(&reopened.1, &runtime())
            .await
            .expect("a reopened realm serves the runtime"),
        sorted(&[&earlier, &later]),
        "the store holds the earlier and the later input, and nothing of the write"
    );
}

// Recovery is not once per scope. A scope recovered once and interrupted
// again is poisoned again and recovered again: the handle of the first
// recovery is refused after the second, and the store holds the batch it
// applied, once, and nothing of the one it never got.
#[tokio::test(start_paused = true)]
async fn a_scope_interrupted_again_after_a_recovery_is_recovered_again() {
    let host = fast_host();
    let opened = open(&host).await;
    let landed = interrupt_a_write(&host, &opened, &runtime(), true).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let first = recover(&opened.1).await;

    interrupt_a_write(&host, &opened, &runtime(), false).await;
    let commits = host.commit_count();
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let second = recover(&opened.1).await;

    let stale = inputs_of(first.as_ref(), &runtime()).await;
    assert!(
        refused(&stale),
        "the handle of the first recovery is refused after the second: {stale:?}"
    );
    assert_eq!(
        inputs_of(second.as_ref(), &runtime())
            .await
            .expect("the scope is served again"),
        sorted(&[&landed]),
        "the scope holds the batch the store applied and nothing of the one it never got"
    );
    assert_eq!(
        host.commit_count(),
        commits,
        "nothing was written by a recovery"
    );
    assert!(
        opened.0.poisoned_scopes().is_empty(),
        "no scope stays poisoned: {:?}",
        opened.0.poisoned_scopes()
    );
    write_input(second.as_ref(), &runtime())
        .await
        .expect("the runtime writes on");
}

// A recovery leaves in the process what the store holds for the runtime and
// nothing else, the entries every open reads included. Each write here gives
// the runtime such an entry where it had none, and the store refuses it: the
// process holds the entry and the store does not. Taking a runtime from the
// store only sets the entries the store holds, so the recovery first drops
// everything the process holds for the runtime. Afterwards the image the
// process holds for the runtime is the one a fresh open over the same store
// holds: the refused entry is gone, and what landed before is there.
#[tokio::test(start_paused = true)]
async fn a_recovered_runtime_holds_what_a_fresh_open_holds() {
    for write in [
        FirstEntry::Snapshot,
        FirstEntry::Lifecycle,
        FirstEntry::DeliveryAuthority,
    ] {
        let host = fast_host();
        let opened = open(&host).await;
        let (session, runtime_id) = a_session();
        let landed = write_input(&opened.1, &runtime_id)
            .await
            .expect("an input lands before the refusal");
        let token = opened.0.fence();
        host.faults.lock().unwrap().conflict = 1;
        let refused_write = write.write(&opened.1, &session).await;
        assert!(
            refused_write.is_err(),
            "{write:?}: the store refused the commit: {refused_write:?}"
        );
        assert!(
            opened
                .1
                .export_runtime_for_test(&runtime_id.0)
                .await
                .contains_key(write.key()),
            "{write:?}: the process holds the entry the store refused"
        );
        // One renew fails: the writer stops, and its next tick acquires again.
        host.faults.lock().unwrap().renew_unavailable = 1;
        the_writer_is_back(&opened.0, token).await;

        let recovered = recover_runtime(&opened.1, &runtime_id).await;
        assert_eq!(
            inputs_of(recovered.as_ref(), &runtime_id)
                .await
                .expect("the recovered scope is served"),
            sorted(&[&landed]),
            "{write:?}: the recovered scope holds what landed before"
        );
        let image = opened.1.export_runtime_for_test(&runtime_id.0).await;
        assert!(
            !image.contains_key(write.key()),
            "{write:?}: the process no longer holds the entry the store refused"
        );
        drop(recovered);
        let reopened = reopen(&host, opened).await;
        inputs_of(&reopened.1, &runtime_id)
            .await
            .expect("a reopened realm serves the runtime");
        assert_eq!(
            image,
            reopened.1.export_runtime_for_test(&runtime_id.0).await,
            "{write:?}: the recovered process holds for the runtime what a fresh open holds"
        );
    }
}

// A runtime whose first write the store refused has no scope in the store.
// The process holds the session the write carried, its catalog entry
// included, and while the scope is poisoned the store's listing of its
// sessions is refused. After the recovery the process holds nothing for the
// runtime: the listing is served and names no session the store does not
// hold. The same write through the recovered handle lands, and a reopened
// realm lists the session.
#[tokio::test(start_paused = true)]
async fn a_runtime_whose_first_write_the_store_refused_holds_nothing_after_the_recovery() {
    let host = fast_host();
    let opened = open(&host).await;
    let (session, runtime_id) = a_session();
    let token = opened.0.fence();
    host.faults.lock().unwrap().conflict = 1;
    let refused_write = FirstEntry::Snapshot.write(&opened.1, &session).await;
    assert!(
        refused_write.is_err(),
        "the store refused the commit: {refused_write:?}"
    );
    assert_eq!(
        host.scope_count(ScopeKind::Session),
        0,
        "the store holds no scope of the runtime"
    );
    let listing = sessions_listed(&opened.1).await;
    assert!(
        listing.is_err(),
        "the listing is refused while the scope is poisoned: {listing:?}"
    );
    // One renew fails: the writer stops, and its next tick acquires again.
    host.faults.lock().unwrap().renew_unavailable = 1;
    the_writer_is_back(&opened.0, token).await;

    let recovered = recover_runtime(&opened.1, &runtime_id).await;
    assert!(
        opened
            .1
            .export_runtime_for_test(&runtime_id.0)
            .await
            .is_empty(),
        "the process holds nothing for the runtime"
    );
    let listing = sessions_listed(&opened.1)
        .await
        .expect("the listing is served again");
    assert!(
        listing.is_empty(),
        "the listing names no session the store does not hold: {listing:?}"
    );
    assert!(
        recovered
            .load_runtime_session_catalog_entry(&runtime_id)
            .await
            .expect("the recovered scope is served")
            .is_none(),
        "the runtime has no catalog entry"
    );
    FirstEntry::Snapshot
        .write(recovered.as_ref(), &session)
        .await
        .expect("the session's first snapshot lands through the recovered handle");
    drop(recovered);
    let reopened = reopen(&host, opened).await;
    let listing = sessions_listed(&reopened.1)
        .await
        .expect("a reopened realm lists its sessions");
    assert_eq!(
        listing.len(),
        1,
        "the store holds the session once: {listing:?}"
    );
}

// The eviction a recovery makes before it takes a runtime from the store, in
// the image the process holds: everything of the one runtime, the entries
// every open reads included, and nothing of any other runtime. The eviction
// of a body, which an archived runtime's last batch makes, keeps those
// entries. Taking a runtime only sets the entries it is given: after a body's
// eviction an entry the store does not hold is still in the image, and after
// the whole eviction the image is what the store holds.
#[tokio::test]
async fn evicting_a_runtime_whole_leaves_nothing_of_it_and_all_of_its_neighbour() {
    use crate::store::memory::journal::TouchScope;
    use crate::store::memory::journal_image::BOOT_FACTS_KEY;

    const EVERY_OPEN_READS: [FirstEntry; 3] = [
        FirstEntry::Snapshot,
        FirstEntry::Lifecycle,
        FirstEntry::DeliveryAuthority,
    ];
    let memory = crate::store::InMemoryRuntimeStore::new_journaled();
    let (evicted, evicted_id) = a_session();
    let (neighbour, neighbour_id) = a_session();
    for session in [&evicted, &neighbour] {
        for entry in EVERY_OPEN_READS {
            entry
                .write(&memory, session)
                .await
                .expect("the in-memory store takes the write");
        }
    }
    let scope = TouchScope::Runtime(evicted_id.0.clone());
    // A runtime's image without its boot facts, which are computed from the
    // rest of it.
    let image_of = |runtime_id: &LogicalRuntimeId| {
        let scope = TouchScope::Runtime(runtime_id.0.clone());
        let memory = &memory;
        async move {
            let mut image = memory
                .journal_export_full(&scope)
                .await
                .expect("the image exports");
            image.remove(BOOT_FACTS_KEY);
            image
        }
    };
    let whole = image_of(&evicted_id).await;
    let beside = image_of(&neighbour_id).await;
    let pinned: BTreeSet<&str> = EVERY_OPEN_READS.iter().map(|entry| entry.key()).collect();
    assert!(
        pinned.iter().all(|key| whole.contains_key(*key)),
        "the runtime holds the entries every open reads: {:?}",
        whole.keys()
    );
    assert!(
        whole.keys().any(|key| !pinned.contains(key.as_str())),
        "the runtime holds a body beside them: {:?}",
        whole.keys()
    );
    // What the store holds for the runtime here: its session, and neither a
    // lifecycle nor a delivery authority with its record.
    let stored: BTreeMap<String, Arc<Vec<u8>>> = whole
        .iter()
        .filter(|(key, _)| !["lc", "rda", "rdr"].contains(&key.split('/').next().unwrap_or("")))
        .map(|(key, value)| (key.clone(), Arc::clone(value)))
        .collect();
    assert!(
        stored.contains_key(FirstEntry::Snapshot.key()) && stored.len() < whole.len(),
        "the store holds the session and less than the process: {:?}",
        stored.keys()
    );

    // The control: a body's eviction keeps the entries every open reads, so
    // the two the store does not hold outlive the import.
    memory.journal_evict_body(&evicted_id.0).await;
    assert_eq!(
        image_of(&evicted_id)
            .await
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        pinned,
        "a body's eviction keeps exactly the entries every open reads"
    );
    memory
        .journal_import(&scope, &stored)
        .await
        .expect("the image takes what the store holds");
    let after_a_body_eviction = image_of(&evicted_id).await;
    assert!(
        after_a_body_eviction.contains_key(FirstEntry::Lifecycle.key())
            && after_a_body_eviction.contains_key(FirstEntry::DeliveryAuthority.key()),
        "after a body's eviction the image keeps entries the store does not hold: {:?}",
        after_a_body_eviction.keys()
    );

    memory.journal_evict_runtime(&evicted_id.0).await;
    assert!(
        memory
            .journal_export_full(&scope)
            .await
            .expect("the image exports")
            .is_empty(),
        "nothing of the evicted runtime is left, its boot facts included"
    );
    assert_eq!(
        image_of(&neighbour_id).await,
        beside,
        "its neighbour holds everything it held"
    );
    memory
        .journal_import(&scope, &stored)
        .await
        .expect("the image takes what the store holds");
    assert_eq!(
        image_of(&evicted_id).await,
        stored,
        "after the whole eviction the image is what the store holds"
    );
    assert_eq!(
        image_of(&neighbour_id).await,
        beside,
        "its neighbour holds everything it held"
    );
}

// A recovery that cannot read the store recovers nothing. The first read it
// makes is refused: the open answers the scope's refusal, the scope stays
// poisoned, and the process holds for the runtime what it held before.
// Nothing is remembered of the attempt: once the store answers, the next open
// recovers the scope.
#[tokio::test(start_paused = true)]
async fn a_recovery_that_cannot_read_the_store_leaves_the_scope_refused() {
    let host = fast_host();
    let opened = open(&host).await;
    let earlier = write_input(&opened.1, &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let held = opened.1.export_runtime_for_test(&runtime().0).await;

    host.faults.lock().unwrap().load_head_unavailable = 1;
    let answer = opened
        .1
        .open_runtime_generation(&runtime())
        .await
        .map(|handle| handle.is_some());
    assert!(
        refused(&answer),
        "a recovery that cannot read the store answers the scope's refusal: {answer:?}"
    );
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );
    assert_eq!(
        opened.1.export_runtime_for_test(&runtime().0).await,
        held,
        "the process holds for the runtime what it held before the attempt"
    );

    let recovered = recover(&opened.1).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&earlier]),
        "the next open recovers the scope"
    );
}

// A recovery dropped while it waits for the store recovers nothing. Its
// caller gives up while the store holds the read of the runtime's rows: the
// scope stays poisoned. The next open recovers it.
#[tokio::test(start_paused = true)]
async fn a_recovery_dropped_while_it_reads_the_store_leaves_the_scope_refused() {
    let host = fast_host();
    let opened = open(&host).await;
    let earlier = write_input(&opened.1, &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;

    host.faults.lock().unwrap().session_read_delay = Some(Duration::from_millis(400));
    let reads = host.read_count();
    let dropped = tokio::time::timeout(
        Duration::from_millis(100),
        opened.1.open_runtime_generation(&runtime()),
    )
    .await;
    assert!(
        dropped.is_err(),
        "the caller gave up while the store held a read of the recovery"
    );
    assert!(
        host.read_count() > reads,
        "the recovery was reading the store when it was dropped"
    );
    host.faults.lock().unwrap().session_read_delay = None;
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );
    assert!(
        opened.1.refuses_runtime_until_reopen(&runtime()),
        "the store answers that it refuses the runtime"
    );

    let recovered = recover(&opened.1).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&earlier]),
        "the next open recovers the scope"
    );
}

// A read of a session waits for no recovery of its scope. While an open
// recovers the scope and reads the store, the scope still refuses its
// calls: every read of the session's committed state answers that refusal
// at once, as it did while the scope's writer was stopped, starts no second
// recovery, and the session has no committed view. The recovery publishes
// the session's view when the scope is served again, before it lets the
// scope go, and the reads then answer what the store holds: the state
// committed before the interrupted write, which never landed.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_answers_the_refusal_while_its_scope_is_recovered_and_the_store_after()
{
    let host = fast_host();
    let opened = open(&host).await;
    let (_session, runtime_id, _base) = committed_session(&opened.1).await;
    // An accepted input is work the runtime owes, so a recovery reads the
    // runtime's rows, which is the read the store holds below.
    write_input(&opened.1, &runtime_id)
        .await
        .expect("a write before the interruption lands");
    let committed = committed_reads(&opened.1, &runtime_id).await;
    assert_eq!(
        waited(&committed),
        Vec::<&str>::new(),
        "the reads answer at once before the interruption"
    );

    interrupt_a_write(&host, &opened, &runtime_id, false).await;
    let refusals = committed_reads(&opened.1, &runtime_id).await;
    assert!(
        refusals
            .values()
            .all(|answer| answer.starts_with("refused: ScopeRefused")),
        "while its writer is stopped the poisoned scope refuses every read: {refusals:?}"
    );
    the_writer_is_back(&opened.0, opened.0.fence()).await;

    host.faults.lock().unwrap().session_read_delay = Some(Duration::from_millis(400));
    let reads = host.read_count();
    let mut recovery = std::pin::pin!(opened.1.open_runtime_generation(&runtime_id));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut recovery)
            .await
            .is_err(),
        "the store holds a read of the recovery"
    );
    assert!(
        host.read_count() > reads,
        "the recovery is reading the store"
    );
    let during = committed_reads(&opened.1, &runtime_id).await;
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads waited for the recovery"
    );
    assert_eq!(
        during, refusals,
        "a read during the recovery answers the scope's refusal"
    );
    assert!(
        !opened.1.has_committed_session_for_test(&runtime_id),
        "a scope that refuses its calls has no committed view"
    );

    host.faults.lock().unwrap().session_read_delay = None;
    recovery
        .await
        .expect("the recovery ends once the store answers")
        .expect("the host store adapter keeps writer generations");
    assert!(
        opened.1.has_committed_session_for_test(&runtime_id),
        "the recovery published the session's view before it let the scope go"
    );
    assert_eq!(
        committed_reads(&opened.1, &runtime_id).await,
        committed,
        "after the recovery the reads answer what the store holds"
    );
}

// A recovery that meets a conflict in the store recovers nothing and changes
// nothing the realm knows of the scope. The store reports two batches at one
// version of the runtime's scope when it is loaded: the open answers the
// scope's refusal, a second open meets the same conflict and answers the
// same, and the scope stays poisoned and known. Once the scope is repaired in
// the store, the next open recovers it with what it held: the failed
// attempts did not make the realm forget the scope.
#[tokio::test(start_paused = true)]
async fn a_recovery_that_meets_a_conflict_in_the_store_leaves_the_scope_as_it_was() {
    let host = fast_host();
    let opened = open(&host).await;
    let earlier = write_input(&opened.1, &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let held = opened.1.export_runtime_for_test(&runtime().0).await;
    let conflicted = host
        .conflict_scope_after_listing(ScopeKind::Session, "rt:rinterrupted~")
        .expect("one conflicted scope");

    for attempt in ["the first", "the second"] {
        let answer = opened
            .1
            .open_runtime_generation(&runtime())
            .await
            .map(|handle| handle.is_some());
        assert!(
            refused(&answer),
            "{attempt} open answers the scope's refusal: {answer:?}"
        );
        assert_eq!(
            opened.0.poisoned_scopes().len(),
            1,
            "{attempt} open leaves the scope poisoned"
        );
        assert!(
            opened.0.quarantined_scopes().is_empty(),
            "{attempt} open quarantines nothing: {:?}",
            opened.0.quarantined_scopes()
        );
        assert_eq!(
            opened.1.export_runtime_for_test(&runtime().0).await,
            held,
            "{attempt} open leaves what the process holds for the runtime"
        );
    }

    host.repair_conflict(ScopeKind::Session, &conflicted);
    let recovered = recover(&opened.1).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&earlier]),
        "the repaired scope is recovered with what the store holds for it"
    );
}

// The token a scope is poisoned under is the one its batch carried, also
// when the writer's next acquire is already waiting. A commit is with the
// store when the writer's renew fails: the writer stops, and at its next
// tick its re-acquire waits for the settle, which holds the fence while a
// batch of the earlier token is out. The store then answers the batch
// unavailable, the settle ends at the fence window, the scope is poisoned,
// and only then is the waiting acquire granted the next token. That token is
// above the one the scope was poisoned under, so opening a generation
// recovers the scope under it: no second acquire is needed.
#[tokio::test(start_paused = true)]
async fn a_scope_poisoned_while_its_writers_acquire_waits_is_recovered_under_that_acquire() {
    let host = fast_host();
    let (realm, store) = open(&host).await;
    let store = Arc::new(store);
    let earlier = write_input(store.as_ref(), &runtime())
        .await
        .expect("a write before the interruption lands");
    let token = realm.fence();

    // The store holds the next commit, answers it unavailable once it lets
    // it go, and fails one renew meanwhile.
    let held = Arc::new(tokio::sync::Notify::new());
    *host.commit_gate.lock().unwrap() = Some(Arc::clone(&held));
    {
        let mut faults = host.faults.lock().unwrap();
        faults.unavailable = 1000;
        faults.load_head_unavailable = 1000;
        faults.renew_unavailable = 1;
    }
    let commits = host.commits_started.load(Ordering::Acquire);
    let call = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { write_input(store.as_ref(), &runtime()).await })
    };
    while host.commits_started.load(Ordering::Acquire) == commits {
        tokio::task::yield_now().await;
    }
    while realm.lease_is_live() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    host.take_calls();
    // Past the writer's next tick: its re-acquire waits for the settle.
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(
        !host
            .take_calls()
            .iter()
            .any(|call| matches!(call, HostCall::AcquireFence)),
        "no acquire reaches the store while a batch of the earlier token is out"
    );
    assert_eq!(realm.fence(), token, "the writer holds the batch's token");

    // The store lets the batch go.
    *host.commit_gate.lock().unwrap() = None;
    let let_go = tokio::time::Instant::now();
    held.notify_waiters();
    let written = call.await.unwrap();
    assert!(
        matches!(
            written,
            Err(RuntimeStoreError::UnsettledAtFenceWindow { .. })
        ),
        "the settle ended at the fence window, its outcome unknown: {written:?}"
    );
    assert!(
        realm.scope_poisoned(&runtime_scope()),
        "the write's scope is poisoned"
    );
    {
        let mut faults = host.faults.lock().unwrap();
        faults.unavailable = 0;
        faults.load_head_unavailable = 0;
    }
    the_writer_is_back(&realm, token).await;
    assert_eq!(
        realm.fence().get(),
        token.get() + 1,
        "the writer acquired once since the batch left"
    );
    assert!(
        let_go.elapsed() < Duration::from_millis(500),
        "that acquire was the one that waited for the settle: no further tick came ({:?})",
        let_go.elapsed()
    );

    let recovered = recover(&store).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&earlier]),
        "the scope is recovered under the token of the acquire that waited"
    );
}

// The future borrows the armed scopes. A caller can cancel that future,
// keep its scopes while the writer reacquires, then drop them. The poison
// has to name the token that actually sent the batch.
#[tokio::test(start_paused = true)]
async fn a_cancelled_batch_recovers_even_if_its_caller_holds_the_scopes_across_reacquire() {
    let host = fast_host();
    let (realm, store) = open(&host).await;
    let earlier = write_input(&store, &runtime()).await.unwrap();
    let token = realm.fence();
    let guards = realm.lock_scopes(&[runtime_scope()]).await;
    let mut scopes = ArmedScopes::new(Arc::clone(&realm), guards);
    scopes.arm();
    *host.commit_gate.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    let sent = host.commits_started.load(Ordering::Acquire);
    let landed = host.commit_count();
    {
        let call = scopes.commit_in_place(vec![(0, ScopeDelta::Full(Default::default()))]);
        tokio::pin!(call);
        tokio::select! {
            result = &mut call => panic!("the host has not replied: {result:?}"),
            () = async {
                while host.commits_started.load(Ordering::Acquire) == sent {
                    tokio::task::yield_now().await;
                }
            } => {}
        }
    }
    *host.commit_gate.lock().unwrap() = None;
    host.faults.lock().unwrap().renew_unavailable = 1;
    the_writer_is_back(&realm, token).await;
    assert_eq!(realm.fence().get(), token.get() + 1);
    assert_eq!(host.commit_count(), landed);
    drop(scopes);

    let recovered = recover(&store).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime()).await.unwrap(),
        sorted(&[&earlier])
    );
    assert!(!realm.scope_poisoned(&runtime_scope()));
}

// The fence decides at the end of a recovery, not at its start. When the
// open begins the writer is live under a later token, so the recovery reads
// the store. While the store holds its read of the runtime's rows the
// writer's renews fail and the writer stops: the recovery's last step is
// refused, the open answers the scope's refusal, and the scope stays
// poisoned. The process then holds for the runtime what the store holds,
// and once the writer is back the next open recovers the scope.
#[tokio::test(start_paused = true)]
async fn a_recovery_whose_writer_stops_while_it_reads_the_store_recovers_nothing() {
    let host = fast_host();
    let opened = open(&host).await;
    let earlier = write_input(&opened.1, &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let token = opened.0.fence();
    let held = opened.1.export_runtime_for_test(&runtime().0).await;

    // The store holds a read of the runtime's rows for longer than the
    // writer's window, and fails every renew meanwhile.
    {
        let mut faults = host.faults.lock().unwrap();
        faults.session_read_delay = Some(Duration::from_secs(4));
        faults.renew_unavailable = 1000;
    }
    let reads = host.read_count();
    let answer = opened
        .1
        .open_runtime_generation(&runtime())
        .await
        .map(|handle| handle.is_some());
    {
        let mut faults = host.faults.lock().unwrap();
        faults.session_read_delay = None;
        faults.renew_unavailable = 0;
    }
    assert!(
        host.read_count() > reads,
        "the writer was live when the open began: the recovery read the store"
    );
    assert!(
        !opened.0.lease_is_live(),
        "the writer stopped while the store held the read"
    );
    assert!(
        refused(&answer),
        "a recovery whose writer stopped meanwhile answers the scope's refusal: {answer:?}"
    );
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );
    let read = inputs_of(&opened.1, &runtime()).await;
    assert!(refused(&read), "a read is refused: {read:?}");
    let left = opened.1.export_runtime_for_test(&runtime().0).await;
    assert_ne!(
        left, held,
        "the attempt put what the store holds in the place of what the process held"
    );

    the_writer_is_back(&opened.0, token).await;
    let recovered = recover(&opened.1).await;
    assert_eq!(
        inputs_of(recovered.as_ref(), &runtime())
            .await
            .expect("the recovered scope is served"),
        sorted(&[&earlier]),
        "the next open recovers the scope"
    );
    assert_eq!(
        opened.1.export_runtime_for_test(&runtime().0).await,
        left,
        "the refused attempt had left what the recovery leaves"
    );
}

// A scope the store reports conflicted is quarantined, not poisoned: what
// the store holds for it is in question, so there is nothing to recover it
// from. Opening a generation is refused, also under a token the writer
// acquired after the quarantine, and the scope stays quarantined.
#[tokio::test(start_paused = true)]
async fn a_scope_the_store_reports_conflicted_is_not_recovered() {
    let host = fast_host();
    {
        let (_realm, store) = open(&host).await;
        write_input(&store, &runtime())
            .await
            .expect("the runtime has a scope in the store");
    }
    host.expire_lease();
    host.conflict_scope(ScopeKind::Session, "rt:rinterrupted~")
        .expect("one conflicted scope");
    let (realm, store) = open(&host).await;
    assert_eq!(
        realm.quarantined_scopes().len(),
        1,
        "the open quarantined the conflicted scope"
    );
    // One renew fails: the writer stops, and its next tick acquires again.
    host.faults.lock().unwrap().renew_unavailable = 1;
    the_writer_is_back(&realm, realm.fence()).await;

    let answer = opened_generation(&host, &store).await;
    assert!(
        refused(&answer),
        "a quarantined scope opens no generation: {answer:?}"
    );
    let read = inputs_of(&store, &runtime()).await;
    assert!(
        refused(&read),
        "nor does a read through the store recover it: {read:?}"
    );
    assert_eq!(
        realm.quarantined_scopes().len(),
        1,
        "the scope stays quarantined"
    );
    assert!(
        store.refuses_runtime_until_reopen(&runtime()),
        "the store goes on refusing the runtime"
    );
}

// A scope poisoned because an adapter rule was broken is not one an
// interrupted writer left behind: nothing says the store holds what the
// runtime should have. Opening a generation is refused, also under a token
// the writer acquired after the poison, and the scope stays poisoned.
#[tokio::test(start_paused = true)]
async fn a_scope_poisoned_for_a_broken_adapter_rule_is_not_recovered() {
    let host = fast_host();
    let (realm, store) = open(&host).await;
    write_input(&store, &runtime())
        .await
        .expect("the runtime has a scope");
    {
        let cell = realm.cell(&runtime_scope());
        let mut state = cell.lock().await;
        realm.poison(&mut state, "a rule of the adapter was broken");
    }
    // One renew fails: the writer stops, and its next tick acquires again.
    host.faults.lock().unwrap().renew_unavailable = 1;
    the_writer_is_back(&realm, realm.fence()).await;

    let answer = opened_generation(&host, &store).await;
    assert!(
        refused(&answer),
        "a scope poisoned for a broken rule opens no generation: {answer:?}"
    );
    let read = inputs_of(&store, &runtime()).await;
    assert!(
        refused(&read),
        "nor does a read through the store recover it: {read:?}"
    );
    assert_eq!(realm.poisoned_scopes().len(), 1, "the scope stays poisoned");
    assert!(
        store.refuses_runtime_until_reopen(&runtime()),
        "the store goes on refusing the runtime"
    );
}

// A realm that lost its fence to another writer recovers nothing: a scope
// that could have been recovered before the loss is refused with the realm
// after it.
#[tokio::test(start_paused = true)]
async fn a_lost_realm_recovers_no_scope() {
    let host = fast_host();
    let opened = open(&host).await;
    interrupt_a_write(&host, &opened, &runtime(), true).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    // The writer stops once more, and another process writes while it is
    // stopped, then dies.
    host.faults.lock().unwrap().renew_unavailable = 1;
    while opened.0.lease_is_live() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    host.expire_lease();
    {
        let other = open(&host).await;
        write_input(&other.1, &LogicalRuntimeId::new("foreign"))
            .await
            .expect("another process writes");
    }
    host.expire_lease();
    // The writer's next tick acquires, lists, and finds a batch it did not
    // write.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        opened.0.realm_poisoned().is_some(),
        "another writer's batch since the stop loses the realm"
    );

    let answer = opened_generation(&host, &opened.1).await;
    assert!(
        matches!(answer, Err(RuntimeStoreError::RealmRefused { .. })),
        "a lost realm opens no generation: {answer:?}"
    );
    assert!(
        opened.1.refuses_runtime_until_reopen(&runtime()),
        "the store goes on refusing the runtime"
    );
}

// A call that needs a scope recovers it
//
// The rows from here on are about what starts a recovery. Any call that
// needs a runtime's scope recovers it once the scope's writer holds its
// fence again, a read included: no caller has to open a generation first.
// The rule a recovery keeps is the one the rows above state, whoever starts
// it.

/// A listing of the store as text a row compares: its entries' `Debug`
/// texts, sorted.
fn listing_text<T: std::fmt::Debug>(listing: &[T]) -> Vec<String> {
    let mut text: Vec<String> = listing.iter().map(|entry| format!("{entry:?}")).collect();
    text.sort();
    text
}

/// One of the store's two listings that read every runtime, by method name,
/// as [`listing_text`].
async fn listed(
    store: &SpiRuntimeStore,
    listing: &'static str,
) -> Result<Vec<String>, RuntimeStoreError> {
    match listing {
        "list_runtime_session_catalog_entries" => sessions_listed(store)
            .await
            .map(|listing| listing_text(&listing)),
        "list_runtime_delivery_authorities" => {
            RuntimeStore::list_runtime_delivery_authorities(store)
                .await
                .map(|listing| listing_text(&listing))
        }
        other => panic!("{other} is not a listing this row makes"),
    }
}

// A read through the store itself is the first call after the writer is
// back. While the writer is stopped the read is refused and asks the store
// nothing. Once the writer holds its fence again the read recovers the
// scope and is served with what the store holds, the batch it applied once.
// Nothing is written; the scope's writer generation advanced, so the handle
// a registration took before the interruption is refused, a read and a write
// alike; and the store itself writes on. Before, the read was refused until
// a generation was opened.
#[tokio::test(start_paused = true)]
async fn a_read_through_the_store_recovers_a_poisoned_scope_once_its_writer_is_back() {
    let host = fast_host();
    let opened = open(&host).await;
    let registered = open_generation(&opened.1, &runtime()).await;
    let earlier = write_input(registered.as_ref(), &runtime())
        .await
        .expect("a write before the interruption lands");
    let landed = interrupt_a_write(&host, &opened, &runtime(), true).await;
    let commits = host.commit_count();

    assert!(
        !opened.0.lease_is_live(),
        "the interrupted writer is stopped"
    );
    let reads = host.read_count();
    let stopped = inputs_of(&opened.1, &runtime()).await;
    assert!(
        refused(&stopped),
        "while its writer is stopped the scope refuses a read: {stopped:?}"
    );
    assert_eq!(
        host.read_count(),
        reads,
        "the refused read asked the store nothing"
    );

    the_writer_is_back(&opened.0, opened.0.fence()).await;
    assert!(
        opened.1.refuses_runtime_until_reopen(&runtime()),
        "until a call recovers the scope the store answers that it refuses the runtime"
    );
    assert_eq!(
        inputs_of(&opened.1, &runtime())
            .await
            .expect("a read through the store recovers the scope"),
        sorted(&[&earlier, &landed]),
        "the read answers what the store holds: the batch it applied, once"
    );
    assert_eq!(host.commit_count(), commits, "nothing was written");
    assert!(
        opened.0.poisoned_scopes().is_empty(),
        "no scope stays poisoned: {:?}",
        opened.0.poisoned_scopes()
    );
    assert!(
        !opened.1.refuses_runtime_until_reopen(&runtime()),
        "the store no longer refuses the runtime"
    );
    let read = inputs_of(registered.as_ref(), &runtime()).await;
    assert!(
        refused(&read),
        "the handle a registration took before the interruption is refused, a read: {read:?}"
    );
    let written = write_input(registered.as_ref(), &runtime()).await;
    assert!(
        refused(&written),
        "the handle a registration took before the interruption is refused, a write: {written:?}"
    );
    let later = write_input(&opened.1, &runtime())
        .await
        .expect("the store writes on");
    drop(registered);
    let reopened = reopen(&host, opened).await;
    assert_eq!(
        inputs_of(&reopened.1, &runtime())
            .await
            .expect("a reopened realm serves the runtime"),
        sorted(&[&earlier, &landed, &later]),
        "the store holds each input once"
    );
}

// A write is such a call too. It finds its writer stopped and waits for the
// writer's next acquire, as every write does; under that acquire it recovers
// the scope and lands on what the store holds: the earlier input and its
// own, and nothing of the interrupted batch, which the store never applied.
#[tokio::test(start_paused = true)]
async fn a_write_through_the_store_recovers_a_poisoned_scope_and_lands_on_what_the_store_holds() {
    let host = fast_host();
    let opened = open(&host).await;
    let earlier = write_input(&opened.1, &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    assert!(
        !opened.0.lease_is_live(),
        "the interrupted writer is stopped"
    );
    let commits = host.commit_count();

    let later = write_input(&opened.1, &runtime())
        .await
        .expect("a write through the store recovers the scope and lands");
    assert_eq!(
        host.commit_count(),
        commits + 1,
        "the write alone was sent: nothing in the interrupted batch's place"
    );
    assert!(
        opened.0.poisoned_scopes().is_empty(),
        "no scope stays poisoned: {:?}",
        opened.0.poisoned_scopes()
    );
    assert_eq!(
        inputs_of(&opened.1, &runtime())
            .await
            .expect("the scope is served"),
        sorted(&[&earlier, &later]),
        "the scope holds the earlier input and the write's, and nothing of the batch"
    );
    let reopened = reopen(&host, opened).await;
    assert_eq!(
        inputs_of(&reopened.1, &runtime())
            .await
            .expect("a reopened realm serves the runtime"),
        sorted(&[&earlier, &later]),
        "the store holds the earlier input and the write's, and nothing of the batch"
    );
}

// Each read of a session's committed state is such a call: the first one
// after the writer is back recovers the session's scope and answers what the
// store holds, whichever read it is, and every read after it answers the
// same. The interrupted write never landed, so that is the state committed
// before it. The session is taken twice: once owing work, so that the
// recovery takes its body from the store, and once owing none, so that the
// recovery takes its status alone and a read of the document loads the body.
#[tokio::test(start_paused = true)]
async fn each_read_of_a_sessions_committed_state_recovers_its_scope() {
    for owes_work in [true, false] {
        for name in COMMITTED_READS {
            let host = fast_host();
            let opened = open(&host).await;
            let (_session, runtime_id, _base) = committed_session(&opened.1).await;
            if owes_work {
                write_input(&opened.1, &runtime_id)
                    .await
                    .expect("a write before the interruption lands");
            }
            let committed = committed_reads(&opened.1, &runtime_id).await;
            interrupt_a_write(&host, &opened, &runtime_id, false).await;
            the_writer_is_back(&opened.0, opened.0.fence()).await;

            let answer = answer_of(&opened.1, &runtime_id, name).await;
            assert_eq!(
                Some(&answer),
                committed.get(name),
                "{name} (owes work: {owes_work}): the first read after the writer is back \
                 answers what the store holds"
            );
            assert!(
                opened.0.poisoned_scopes().is_empty(),
                "{name} (owes work: {owes_work}): the read recovered the scope: {:?}",
                opened.0.poisoned_scopes()
            );
            assert_eq!(
                committed_reads(&opened.1, &runtime_id).await,
                committed,
                "{name} (owes work: {owes_work}): every read answers what the store holds \
                 afterwards"
            );
        }
    }
}

// The recovery a read starts holds no other read of the session. The store
// holds the recovery's read of the runtime's rows: the read that started the
// recovery waits for it, and every other read of the session's committed
// state answers the scope's refusal at once meanwhile, as it does while an
// open recovers the scope, and starts no second recovery. When the store
// answers, the first read answers what the store holds, and so does every
// read after it. The realm's record counts no call as waiting for the scope
// or for the store's gate, while the recovery runs and after it.
#[tokio::test(start_paused = true)]
async fn a_read_that_recovers_a_scope_holds_no_other_read_of_the_session() {
    const FIRST: &str = "load_runtime_session_catalog_entry";
    let host = fast_host();
    let opened = open(&host).await;
    let (_session, runtime_id, _base) = committed_session(&opened.1).await;
    // An accepted input is work the runtime owes, so a recovery reads the
    // runtime's rows, which is the read the store holds below.
    write_input(&opened.1, &runtime_id)
        .await
        .expect("a write before the interruption lands");
    let committed = committed_reads(&opened.1, &runtime_id).await;

    interrupt_a_write(&host, &opened, &runtime_id, false).await;
    let refusals = committed_reads(&opened.1, &runtime_id).await;
    assert!(
        refusals
            .values()
            .all(|answer| answer.starts_with("refused: ScopeRefused")),
        "while its writer is stopped the poisoned scope refuses every read: {refusals:?}"
    );
    the_writer_is_back(&opened.0, opened.0.fence()).await;

    host.faults.lock().unwrap().session_read_delay = Some(Duration::from_millis(400));
    let reads = host.read_count();
    let mut first = std::pin::pin!(answer_of(&opened.1, &runtime_id, FIRST));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut first)
            .await
            .is_err(),
        "the store holds a read of the recovery the first read started"
    );
    assert!(
        host.read_count() > reads,
        "the recovery is reading the store"
    );
    let recovering = host.read_count();
    let during = committed_reads(&opened.1, &runtime_id).await;
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads waited for the recovery"
    );
    assert_eq!(
        during, refusals,
        "a read during the recovery answers the scope's refusal"
    );
    assert_eq!(
        host.read_count(),
        recovering,
        "the reads during the recovery asked the store nothing"
    );
    assert!(
        !opened.1.has_committed_session_for_test(&runtime_id),
        "a scope that refuses its calls has no committed view"
    );
    // Each of those reads tried the gate and the scope as the first one
    // did, was refused the scope, and let its try go at once: none is left
    // counted as waiting, for the scope or for the gate.
    let scope = crate::store::spi::handoff::LockKey::Scope(ScopeId::new(
        RUNTIME_FAMILY,
        runtime_id.0.clone(),
    ));
    assert_eq!(
        (
            opened.0.handoff().queued_for(&scope),
            opened.1.queued_for_the_gate_for_test()
        ),
        (0, 0),
        "a read that answered the refusal is still counted as queued for the scope or the gate"
    );

    host.faults.lock().unwrap().session_read_delay = None;
    let answer = first.await;
    assert_eq!(
        Some(&answer),
        committed.get(FIRST),
        "the read that recovered the scope answers what the store holds"
    );
    assert!(
        opened.1.has_committed_session_for_test(&runtime_id),
        "the recovery published the session's view before it let the scope go"
    );
    assert_eq!(
        committed_reads(&opened.1, &runtime_id).await,
        committed,
        "after the recovery the reads answer what the store holds"
    );
    assert_eq!(
        opened
            .0
            .generation_of(&ScopeId::new(RUNTIME_FAMILY, runtime_id.0.clone())),
        1,
        "the scope was recovered once"
    );
    assert_eq!(
        (
            opened.0.handoff().queued_for(&scope),
            opened.1.queued_for_the_gate_for_test()
        ),
        (0, 0),
        "once every read has answered, the record counts no call as queued for the scope or the \
         gate"
    );
}

// Two calls that find the scope poisoned recover it once. The first takes
// the scope and reads the store; the second waits for the scope, as a call
// waits for any call that holds it, finds it served and is answered.
#[tokio::test(start_paused = true)]
async fn two_calls_that_find_a_scope_poisoned_recover_it_once() {
    let host = fast_host();
    let opened = open(&host).await;
    let earlier = write_input(&opened.1, &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;

    host.faults.lock().unwrap().session_read_delay = Some(Duration::from_millis(400));
    let id = runtime();
    let (one, other) = tokio::join!(inputs_of(&opened.1, &id), inputs_of(&opened.1, &id));
    host.faults.lock().unwrap().session_read_delay = None;
    for (answer, call) in [(one, "the first call"), (other, "the second call")] {
        assert_eq!(
            answer.unwrap_or_else(|error| panic!("{call} is served: {error:?}")),
            sorted(&[&earlier]),
            "{call} answers what the store holds"
        );
    }
    assert_eq!(
        opened.0.generation_of(&runtime_scope()),
        1,
        "the scope was recovered once"
    );
}

// A handle stamped with a generation of the runtime recovers nothing by a
// call of its own: what its holder built from the store is from before the
// interruption. With the writer back, a read and a write through the handle
// a registration took before the interruption are refused, the store is
// asked nothing, and the scope stays poisoned. A call through the store
// itself then recovers the scope, and the handle stays refused.
#[tokio::test(start_paused = true)]
async fn a_stamped_handle_recovers_nothing_by_a_call_of_its_own() {
    let host = fast_host();
    let opened = open(&host).await;
    let registered = open_generation(&opened.1, &runtime()).await;
    let earlier = write_input(registered.as_ref(), &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let calls = (host.read_count(), host.commit_count());

    let read = inputs_of(registered.as_ref(), &runtime()).await;
    assert!(
        refused(&read),
        "a read through the stamped handle is refused: {read:?}"
    );
    let written = write_input(registered.as_ref(), &runtime()).await;
    assert!(
        refused(&written),
        "a write through the stamped handle is refused: {written:?}"
    );
    assert_eq!(
        (host.read_count(), host.commit_count()),
        calls,
        "the refused calls asked the store nothing"
    );
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );

    assert_eq!(
        inputs_of(&opened.1, &runtime())
            .await
            .expect("a read through the store recovers the scope"),
        sorted(&[&earlier]),
        "the read through the store answers what the store holds"
    );
    let read = inputs_of(registered.as_ref(), &runtime()).await;
    assert!(
        refused(&read),
        "the stamped handle stays refused after the recovery: {read:?}"
    );
}

// The rule a recovery keeps is the same whoever starts it. A batch in doubt
// under a writer that never stopped may still land: a read and a write
// through the store are refused under the token the scope was poisoned
// under, however long the writer goes on renewing that token, and the store
// is asked nothing.
#[tokio::test(start_paused = true)]
async fn a_call_recovers_nothing_under_the_token_its_scope_was_poisoned_under() {
    let host = fast_host();
    let (opened, _input) = in_doubt_under_a_live_writer(&host).await;
    let token = opened.0.fence();
    for moment in ["at once", "three renews later"] {
        let calls = (host.read_count(), host.commit_count());
        let read = inputs_of(&opened.1, &runtime()).await;
        assert!(refused(&read), "{moment} a read is refused: {read:?}");
        let written = write_input(&opened.1, &runtime()).await;
        assert!(
            refused(&written),
            "{moment} a write is refused: {written:?}"
        );
        assert_eq!(
            (host.read_count(), host.commit_count()),
            calls,
            "{moment} the refused calls asked the store nothing"
        );
        assert_eq!(
            opened.0.poisoned_scopes().len(),
            1,
            "{moment} the scope stays poisoned"
        );
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(
            opened.0.lease_is_live() && opened.0.fence() == token,
            "the writer renewed the token the batch carries"
        );
    }
}

// The rule with a read as the trigger, on both sides of its boundary: a
// scope is recovered only under a writer that acquired its fence again,
// never under one that never stopped. A commit the store refused under a
// live writer is poisoned under the token that writer still holds: every
// read of the session's committed state, a read of its inputs and a write
// through the store are refused, however long the writer goes on renewing
// that token, and the store is asked nothing. Once the writer stopped and
// acquired again, the first read recovers the scope and the reads answer
// what the store holds.
#[tokio::test(start_paused = true)]
async fn a_read_recovers_a_scope_only_under_a_writer_that_acquired_again() {
    let host = fast_host();
    let opened = open(&host).await;
    let (_session, runtime_id, _base) = committed_session(&opened.1).await;
    let committed = committed_reads(&opened.1, &runtime_id).await;
    let token = opened.0.fence();
    host.faults.lock().unwrap().conflict = 1;
    let refused_write = write_input(&opened.1, &runtime_id).await;
    assert!(
        refused_write.is_err(),
        "the store refused the commit: {refused_write:?}"
    );
    assert!(
        opened.0.lease_is_live() && opened.0.fence() == token,
        "the writer never stopped: it holds the token the refused batch carried"
    );

    for moment in ["at once", "three renews later"] {
        let calls = (host.read_count(), host.commit_count());
        let reads = committed_reads(&opened.1, &runtime_id).await;
        assert!(
            reads
                .values()
                .all(|answer| answer.starts_with("refused: ScopeRefused")),
            "{moment} every read of the committed state is refused: {reads:?}"
        );
        let read = inputs_of(&opened.1, &runtime_id).await;
        assert!(
            refused(&read),
            "{moment} a read of the inputs is refused: {read:?}"
        );
        let written = write_input(&opened.1, &runtime_id).await;
        assert!(
            refused(&written),
            "{moment} a write is refused: {written:?}"
        );
        assert_eq!(
            (host.read_count(), host.commit_count()),
            calls,
            "{moment} the refused calls asked the store nothing"
        );
        assert_eq!(
            opened.0.poisoned_scopes().len(),
            1,
            "{moment} the scope stays poisoned"
        );
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(
            opened.0.lease_is_live() && opened.0.fence() == token,
            "the writer renewed the token the refused batch carried"
        );
    }

    // One renew fails: the writer stops, and its next tick acquires again.
    host.faults.lock().unwrap().renew_unavailable = 1;
    the_writer_is_back(&opened.0, token).await;
    assert_eq!(
        committed_reads(&opened.1, &runtime_id).await,
        committed,
        "under the writer's next token the first read recovers the scope, and the reads answer \
         what the store holds"
    );
    assert!(
        opened.0.poisoned_scopes().is_empty(),
        "no scope stays poisoned: {:?}",
        opened.0.poisoned_scopes()
    );
}

// A recovery a read starts that cannot read the store recovers nothing, as
// one an open starts. The read answers the scope's refusal and not the
// store's failure, the scope stays poisoned, and the process holds for the
// runtime what it held before. Nothing is remembered of the attempt: the
// next read recovers the scope.
#[tokio::test(start_paused = true)]
async fn a_read_whose_recovery_cannot_read_the_store_answers_the_scopes_refusal() {
    let host = fast_host();
    let opened = open(&host).await;
    let earlier = write_input(&opened.1, &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let held = opened.1.export_runtime_for_test(&runtime().0).await;

    host.faults.lock().unwrap().load_head_unavailable = 1;
    let answer = inputs_of(&opened.1, &runtime()).await;
    assert_eq!(
        host.faults.lock().unwrap().load_head_unavailable,
        0,
        "the read started a recovery, whose first read of the store failed"
    );
    assert!(
        refused(&answer),
        "a read whose recovery cannot read the store answers the scope's refusal: {answer:?}"
    );
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );
    assert_eq!(
        opened.1.export_runtime_for_test(&runtime().0).await,
        held,
        "the process holds for the runtime what it held before the attempt"
    );

    assert_eq!(
        inputs_of(&opened.1, &runtime())
            .await
            .expect("the next read recovers the scope"),
        sorted(&[&earlier]),
        "the next read answers what the store holds"
    );
}

// The same for a read of a session's committed state, which starts its
// recovery without waiting for the scope. The read whose recovery cannot
// read the store answers the scope's refusal, the scope stays poisoned and
// has no committed view, and the next read recovers it.
#[tokio::test(start_paused = true)]
async fn a_read_of_the_committed_state_whose_recovery_cannot_read_the_store_answers_the_refusal() {
    const READ: &str = "load_runtime_session_catalog_entry";
    let host = fast_host();
    let opened = open(&host).await;
    let (_session, runtime_id, _base) = committed_session(&opened.1).await;
    let committed = committed_reads(&opened.1, &runtime_id).await;
    interrupt_a_write(&host, &opened, &runtime_id, false).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;

    host.faults.lock().unwrap().load_head_unavailable = 1;
    let answer = answer_of(&opened.1, &runtime_id, READ).await;
    assert_eq!(
        host.faults.lock().unwrap().load_head_unavailable,
        0,
        "the read started a recovery, whose first read of the store failed"
    );
    assert!(
        answer.starts_with("refused: ScopeRefused"),
        "a read whose recovery cannot read the store answers the scope's refusal: {answer}"
    );
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );
    assert!(
        !opened.1.has_committed_session_for_test(&runtime_id),
        "a scope that refuses its calls has no committed view"
    );

    assert_eq!(
        Some(&answer_of(&opened.1, &runtime_id, READ).await),
        committed.get(READ),
        "the next read recovers the scope and answers what the store holds"
    );
}

// A read dropped while the recovery it started waits for the store recovers
// nothing. Its caller gives up while the store holds the read of the
// runtime's rows: the scope stays poisoned, and the next read recovers it.
#[tokio::test(start_paused = true)]
async fn a_read_dropped_while_its_recovery_reads_the_store_leaves_the_scope_refused() {
    let host = fast_host();
    let opened = open(&host).await;
    let earlier = write_input(&opened.1, &runtime())
        .await
        .expect("a write before the interruption lands");
    interrupt_a_write(&host, &opened, &runtime(), false).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;

    host.faults.lock().unwrap().session_read_delay = Some(Duration::from_millis(400));
    let reads = host.read_count();
    let dropped =
        tokio::time::timeout(Duration::from_millis(100), inputs_of(&opened.1, &runtime())).await;
    assert!(
        dropped.is_err(),
        "the caller gave up while the store held a read of the recovery: {dropped:?}"
    );
    assert!(
        host.read_count() > reads,
        "the recovery was reading the store when the read was dropped"
    );
    host.faults.lock().unwrap().session_read_delay = None;
    assert_eq!(
        opened.0.poisoned_scopes().len(),
        1,
        "the scope stays poisoned"
    );

    assert_eq!(
        inputs_of(&opened.1, &runtime())
            .await
            .expect("the next read recovers the scope"),
        sorted(&[&earlier]),
        "the next read answers what the store holds"
    );
}

// The store's two listings that read every runtime are refused while one
// runtime scope is poisoned, for every runtime. A listing is a call that
// needs those scopes: once the writer is back it first recovers each
// poisoned runtime scope the writer fence recovers, and then lists what the
// store holds. Here one session's write was interrupted and never landed,
// and another session was never touched: the listing answers what it
// answered before the interruption. Before, it was refused until a
// generation of the interrupted session was opened.
#[tokio::test(start_paused = true)]
async fn a_listing_of_every_runtime_recovers_the_scopes_that_refuse_it() {
    for listing in [
        "list_runtime_session_catalog_entries",
        "list_runtime_delivery_authorities",
    ] {
        let host = fast_host();
        let opened = open(&host).await;
        let (session, interrupted, _base) = committed_session(&opened.1).await;
        FirstEntry::DeliveryAuthority
            .write(&opened.1, &session)
            .await
            .expect("the session's delivery authority lands");
        let (_other, _untouched, _base) = committed_session(&opened.1).await;
        let before = listed(&opened.1, listing)
            .await
            .unwrap_or_else(|error| panic!("{listing} before the interruption: {error:?}"));
        assert!(!before.is_empty(), "{listing} lists the session");

        interrupt_a_write(&host, &opened, &interrupted, false).await;
        let stopped = listed(&opened.1, listing).await;
        assert!(
            refused(&stopped),
            "{listing}: while the writer is stopped the listing is refused: {stopped:?}"
        );
        the_writer_is_back(&opened.0, opened.0.fence()).await;

        let after = listed(&opened.1, listing).await.unwrap_or_else(|error| {
            panic!("{listing} recovers the scope that refused it: {error:?}")
        });
        assert_eq!(
            after, before,
            "{listing} answers what the store holds: what it answered before the interruption"
        );
        assert!(
            opened.0.poisoned_scopes().is_empty(),
            "{listing}: no scope stays poisoned: {:?}",
            opened.0.poisoned_scopes()
        );
    }
}

// Separate opens of one realm observe a single session image. In
// particular, the second opener must not recreate its pre-recovery view
// when it asks for a fresh generation after the first opener recovered.
#[tokio::test(start_paused = true)]
async fn another_open_of_the_same_realm_reads_the_recovered_image() {
    let host = fast_host();
    let opened = open(&host).await;
    let other = SpiRuntimeStore::open(Arc::clone(&opened.0))
        .await
        .expect("second open");
    let stale = open_generation(&other, &runtime()).await;
    let first = write_input(&opened.1, &runtime())
        .await
        .expect("initial input");
    let landed = interrupt_a_write(&host, &opened, &runtime(), true).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    let current = recover(&opened.1).await;
    assert!(refused(&inputs_of(stale.as_ref(), &runtime()).await));
    let fresh = open_generation(&other, &runtime()).await;
    let expected = sorted(&[&first, &landed]);
    assert_eq!(
        inputs_of(current.as_ref(), &runtime()).await.unwrap(),
        expected
    );
    assert_eq!(
        inputs_of(fresh.as_ref(), &runtime()).await.unwrap(),
        expected
    );
}

#[tokio::test(start_paused = true)]
async fn another_open_of_the_same_realm_cannot_erase_the_recovered_batch() {
    let host = fast_host();
    let opened = open(&host).await;
    let other = SpiRuntimeStore::open(Arc::clone(&opened.0))
        .await
        .expect("second open");
    let first = write_input(&opened.1, &runtime())
        .await
        .expect("initial input");
    let landed = interrupt_a_write(&host, &opened, &runtime(), true).await;
    the_writer_is_back(&opened.0, opened.0.fence()).await;
    drop(recover(&opened.1).await);
    let next = write_input(&other, &runtime())
        .await
        .expect("write after recovery");
    assert_eq!(
        inputs_of(&opened.1, &runtime()).await.unwrap(),
        sorted(&[&first, &landed, &next]),
        "the adapter that recovered the batch also sees the next write",
    );
    drop(other);
    let reopened = reopen(&host, opened).await;
    assert_eq!(
        inputs_of(&reopened.1, &runtime()).await.unwrap(),
        sorted(&[&first, &landed, &next]),
    );
}

#[tokio::test(start_paused = true)]
async fn another_open_of_the_same_realm_shares_execution_custody() {
    let host = fast_host();
    let realm = SpiRealm::open(Arc::clone(&host) as _, SpiRealmConfig::default())
        .await
        .expect("realm opens");
    let (a, b) = tokio::join!(
        SpiRuntimeStore::open(Arc::clone(&realm)),
        SpiRuntimeStore::open(Arc::clone(&realm)),
    );
    let (a, b) = (a.expect("first open"), b.expect("second open"));
    let claim = a
        .execution_custody()
        .expect("first custody")
        .try_acquire_governed()
        .expect("claim before recovery");
    let input = write_input(&a, &runtime()).await.expect("first write");
    let custody = b.execution_custody().expect("second custody");
    assert!(custody.owns_governed_claim(&claim));
    assert!(custody.try_acquire_shared().is_err());
    drop((a, b));
    let reopened = SpiRuntimeStore::open(realm).await.expect("same realm");
    let custody = reopened.execution_custody().expect("same custody");
    assert!(custody.owns_governed_claim(&claim));
    drop(claim);
    assert!(custody.try_acquire_shared().is_ok());
    assert_eq!(
        inputs_of(&reopened, &runtime()).await.unwrap(),
        sorted(&[&input])
    );
}
