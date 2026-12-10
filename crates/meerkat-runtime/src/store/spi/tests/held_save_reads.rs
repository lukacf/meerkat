//! A read of a session whose save is with the host.
//!
//! A save changes the adapter's memory first and holds the session's scope
//! until its batch settled. These rows hold a save's batch at the host and
//! read the same session meanwhile. The reads a session read makes answer
//! the committed state, the state the host holds, at once; a read outside
//! that list still waits for the batch.

use meerkat_core::SessionLifecycleTerminal;
use meerkat_core::lifecycle::RunId;
use meerkat_core::types::{Message, UserMessage};

use super::*;
use crate::store::recovery_obligation::scan_contract;
use crate::store::{
    PreparedWholeBlobProvisionalTail, SerializedSessionSnapshot, WholeBlobStoreAuthority,
};

/// How long a read may take before a row calls it a wait. The rows run on a
/// paused clock, which moves only while every task waits: a read that
/// answers at once takes none of it.
const AT_ONCE: Duration = Duration::from_secs(1);

/// What a read that waited is recorded as: one that did not answer within
/// [`AT_ONCE`], and one that answered only after the paused clock had moved.
const WAITED: &str = "WAITED";

/// The store reads that answer the committed state without waiting for a
/// save of their session, by method name: the ones a session read makes.
pub(super) const COMMITTED_READS: [&str; 8] = [
    "load_committed_whole_blob_bytes",
    "load_committed_whole_blob_snapshot",
    "load_machine_lifecycle_record",
    "load_runtime_session_catalog_entry",
    "load_session_boundary_authority",
    "load_session_resume_observation",
    "load_whole_blob_store_authority",
    "observe_machine_lifecycle",
];

pub(super) async fn open_shared(host: &Arc<TestHost>) -> (Arc<SpiRealm>, Arc<SpiRuntimeStore>) {
    let (realm, store) = open(host).await;
    (realm, Arc::new(store))
}

/// What one store read answered, as text: [`WAITED`] when it did not answer
/// within [`AT_ONCE`], or answered only after the paused clock had moved (it
/// waited for part of that time).
async fn told<T: std::fmt::Debug>(
    read: impl std::future::Future<Output = Result<T, RuntimeStoreError>>,
) -> String {
    let started = tokio::time::Instant::now();
    let answer = tokio::time::timeout(AT_ONCE, read).await;
    if tokio::time::Instant::now() != started {
        return WAITED.to_string();
    }
    match answer {
        Ok(Ok(value)) => format!("{value:?}"),
        Ok(Err(error)) => format!("refused: {error:?}"),
        Err(_) => WAITED.to_string(),
    }
}

/// The reads of [`COMMITTED_READS`] of one session, each by its method name
/// with what it answered.
pub(super) async fn committed_reads(
    store: &SpiRuntimeStore,
    id: &LogicalRuntimeId,
) -> BTreeMap<&'static str, String> {
    let mut reads = BTreeMap::new();
    reads.insert(
        "load_whole_blob_store_authority",
        told(store.load_whole_blob_store_authority(id)).await,
    );
    reads.insert(
        "load_session_boundary_authority",
        told(store.load_session_boundary_authority(id)).await,
    );
    reads.insert(
        "load_session_resume_observation",
        told(store.load_session_resume_observation(id)).await,
    );
    reads.insert(
        "load_runtime_session_catalog_entry",
        told(store.load_runtime_session_catalog_entry(id)).await,
    );
    reads.insert(
        "load_committed_whole_blob_snapshot",
        told(store.load_committed_whole_blob_snapshot(id)).await,
    );
    reads.insert(
        "load_committed_whole_blob_bytes",
        told(
            store
                .session_authority_ops()
                .load_committed_whole_blob_bytes(id),
        )
        .await,
    );
    reads.insert(
        "load_machine_lifecycle_record",
        told(store.load_machine_lifecycle_record(id)).await,
    );
    reads.insert(
        "observe_machine_lifecycle",
        told(store.observe_machine_lifecycle(id)).await,
    );
    assert_eq!(
        reads.keys().copied().collect::<Vec<_>>(),
        COMMITTED_READS.to_vec(),
        "the rows read the list they name"
    );
    reads
}

/// The reads that waited, by name.
pub(super) fn waited(reads: &BTreeMap<&'static str, String>) -> Vec<&'static str> {
    reads
        .iter()
        .filter(|(_, answer)| answer.as_str() == WAITED)
        .map(|(name, _)| *name)
        .collect()
}

/// The reads the two sets answer differently, by name.
pub(super) fn differing(
    one: &BTreeMap<&'static str, String>,
    other: &BTreeMap<&'static str, String>,
) -> Vec<&'static str> {
    one.iter()
        .filter(|(name, answer)| other.get(*name) != Some(*answer))
        .map(|(name, _)| *name)
        .collect()
}

pub(super) fn snapshot_of(session: &meerkat_core::Session) -> SerializedSessionSnapshot {
    SerializedSessionSnapshot {
        session_snapshot: Arc::new(serde_json::to_vec(session).unwrap()),
    }
}

/// A session with one committed document and a registered, idle runtime,
/// and that document's authority.
pub(super) async fn committed_session(
    store: &SpiRuntimeStore,
) -> (
    meerkat_core::Session,
    LogicalRuntimeId,
    WholeBlobStoreAuthority,
) {
    let mut session = meerkat_core::Session::new();
    session.push(Message::User(UserMessage::text("the committed base")));
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    store
        .commit_session_snapshot(&runtime_id, snapshot_of(&session))
        .await
        .expect("the committed base");
    store
        .commit_machine_lifecycle(&runtime_id, idle_lifecycle(&runtime_id), &[])
        .await
        .expect("the runtime is registered");
    let base = store
        .load_whole_blob_store_authority(&runtime_id)
        .await
        .unwrap()
        .expect("a committed base");
    (session, runtime_id, base)
}

/// Hold every commit at the host from now on, and answer the gate that lets
/// one through.
pub(super) fn hold_commits(host: &TestHost) -> Arc<tokio::sync::Notify> {
    let gate = Arc::new(tokio::sync::Notify::new());
    *host.commit_gate.lock().unwrap() = Some(Arc::clone(&gate));
    gate
}

/// Let the held commit through, and every later one.
pub(super) fn release_commits(host: &TestHost, gate: &tokio::sync::Notify) {
    *host.commit_gate.lock().unwrap() = None;
    gate.notify_one();
}

/// Wait until the host has one more commit than `sent`: the batch of `save`
/// is with the host, held at its gate. A save that ended before its batch
/// reached the host fails the row with its outcome.
pub(super) async fn until_the_batch_is_with_the_host<T: std::fmt::Debug>(
    host: &TestHost,
    sent: u64,
    save: &mut tokio::task::JoinHandle<Result<T, RuntimeStoreError>>,
) {
    while host.commits_started.load(Ordering::Acquire) == sent {
        if save.is_finished() {
            let outcome = save.await;
            panic!("the save ended before its batch reached the host: {outcome:?}");
        }
        tokio::task::yield_now().await;
    }
}

/// Start `save` on a task of its own, and wait until its batch is with the
/// host.
pub(super) async fn start_save<T: std::fmt::Debug + Send + 'static>(
    host: &TestHost,
    save: impl std::future::Future<Output = Result<T, RuntimeStoreError>> + Send + 'static,
) -> tokio::task::JoinHandle<Result<T, RuntimeStoreError>> {
    let sent = host.commits_started.load(Ordering::Acquire);
    let mut save = tokio::spawn(save);
    until_the_batch_is_with_the_host(host, sent, &mut save).await;
    save
}

/// Start a save that replaces the session's committed document with
/// `session`, and wait until its batch is with the host.
pub(super) async fn start_document_commit(
    host: &TestHost,
    store: &Arc<SpiRuntimeStore>,
    runtime_id: &LogicalRuntimeId,
    session: &meerkat_core::Session,
) -> tokio::task::JoinHandle<Result<(), RuntimeStoreError>> {
    let store = Arc::clone(store);
    let runtime_id = runtime_id.clone();
    let snapshot = snapshot_of(session);
    start_save(host, async move {
        store.commit_session_snapshot(&runtime_id, snapshot).await
    })
    .await
}

/// The reads of the list that answer the committed document: the six a save
/// of a new document changes once it landed.
const DOCUMENT_READS: [&str; 6] = [
    "load_committed_whole_blob_bytes",
    "load_committed_whole_blob_snapshot",
    "load_runtime_session_catalog_entry",
    "load_session_boundary_authority",
    "load_session_resume_observation",
    "load_whole_blob_store_authority",
];

/// The reads of the list that answer the runtime's lifecycle: the four a
/// lifecycle commit changes once it landed (the catalog entry carries the
/// runtime's state, and the resume observation carries both).
const LIFECYCLE_READS: [&str; 4] = [
    "load_machine_lifecycle_record",
    "load_runtime_session_catalog_entry",
    "load_session_resume_observation",
    "observe_machine_lifecycle",
];

/// The next process over `host`. This process ends first: its store and its
/// realm are gone, its lease is over, and a batch or an answer the host
/// still held never arrives (the row has aborted the caller of that save).
async fn the_next_process(
    host: &Arc<TestHost>,
    realm: Arc<SpiRealm>,
    store: Arc<SpiRuntimeStore>,
) -> Arc<SpiRuntimeStore> {
    drop(store);
    drop(realm);
    host.expire_lease();
    *host.commit_gate.lock().unwrap() = None;
    open_shared(host).await.1
}

/// What the next process over `host` reads for the session
/// ([`the_next_process`]).
async fn read_by_the_next_process(
    host: &Arc<TestHost>,
    realm: Arc<SpiRealm>,
    store: Arc<SpiRuntimeStore>,
    runtime_id: &LogicalRuntimeId,
) -> BTreeMap<&'static str, String> {
    let restarted = the_next_process(host, realm, store).await;
    committed_reads(&restarted, runtime_id).await
}

/// How many messages the session's committed document holds, as `store`
/// reads it.
async fn committed_messages(store: &SpiRuntimeStore, runtime_id: &LogicalRuntimeId) -> usize {
    store
        .load_committed_whole_blob_snapshot(runtime_id)
        .await
        .expect("the committed document")
        .expect("a committed document")
        .session()
        .messages()
        .len()
}

/// Make the host apply the batch of the next save and keep its answer: the
/// first attempt passes the gate, is applied and answers that its outcome is
/// unknown; the read of the head that would settle it fails once; and the
/// retry waits at the gate. Answers the gate.
fn apply_and_keep_the_answer(host: &TestHost) -> Arc<tokio::sync::Notify> {
    let gate = hold_commits(host);
    gate.notify_one();
    let mut faults = host.faults.lock().unwrap();
    faults.indeterminate_after_apply = 1;
    faults.load_head_unavailable = 1;
    gate
}

/// Start a save that replaces the session's committed document with
/// `session` on a host prepared by [`apply_and_keep_the_answer`], and wait
/// until the host has applied its batch and keeps the answer of the retry.
/// The retry follows a pause of the settle, so the paused clock has to move:
/// the wait sleeps.
async fn start_applied_document_commit(
    host: &TestHost,
    store: &Arc<SpiRuntimeStore>,
    runtime_id: &LogicalRuntimeId,
    session: &meerkat_core::Session,
) -> tokio::task::JoinHandle<Result<(), RuntimeStoreError>> {
    let sent = host.commits_started.load(Ordering::Acquire);
    let mut save = {
        let store = Arc::clone(store);
        let runtime_id = runtime_id.clone();
        let snapshot = snapshot_of(session);
        tokio::spawn(async move { store.commit_session_snapshot(&runtime_id, snapshot).await })
    };
    while host.commits_started.load(Ordering::Acquire) < sent + 2 {
        if save.is_finished() {
            let outcome = (&mut save).await;
            panic!("the save ended before the host kept its answer: {outcome:?}");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    save
}

// The acceptance row. A run's round commit (the candidate document its run
// writes at every round) is with the host, which holds it. Every read of
// the list answers at once, and answers what it answered before the save:
// the committed state. A round commit leaves the committed document as it
// is, so the list answers the same once the batch landed. The run's
// candidate is outside the list: its read waits for the batch, and shows
// the round only once the batch landed.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_round_commit_the_host_holds_answers_the_committed_state_at_once()
{
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, base) = committed_session(&store).await;
    let run_id = RunId::new();
    session.push(Message::User(UserMessage::text("the run's first round")));
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare_from_session(
                base.clone(),
                run_id.clone(),
                1,
                &session,
            )
            .unwrap(),
        )
        .await
        .expect("the first round commit");
    let before = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&before), Vec::<&str>::new(), "no save is in flight");
    let first_round = told(store.load_whole_blob_provisional_tail(&runtime_id)).await;

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the run's second round")));
    let save = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        let prepared =
            PreparedWholeBlobProvisionalTail::prepare_from_session(base, run_id, 2, &session)
                .unwrap();
        start_save(&host, async move {
            store
                .write_prepared_whole_blob_provisional_tail(&runtime_id, prepared)
                .await
        })
        .await
    };

    let during = committed_reads(&store, &runtime_id).await;
    assert!(!save.is_finished(), "the host still holds the save's batch");
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its save"
    );
    assert_eq!(
        differing(&during, &before),
        Vec::<&str>::new(),
        "these reads answered something other than the committed state during the save"
    );
    assert_eq!(
        told(store.load_whole_blob_provisional_tail(&runtime_id)).await,
        WAITED,
        "the run's candidate is outside the list: its read waits for the batch"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the second round commit lands");
    let after = committed_reads(&store, &runtime_id).await;
    assert_eq!(
        differing(&after, &before),
        Vec::<&str>::new(),
        "a round commit leaves the committed document as it is"
    );
    let second_round = told(store.load_whole_blob_provisional_tail(&runtime_id)).await;
    assert!(
        second_round != WAITED && second_round != first_round,
        "the round shows once its batch landed: {second_round}"
    );
}

// The same for a save that replaces the committed document. During the save
// a reader is told the document the host holds, by its stored authority,
// its boundary authority, its resume observation, its catalog entry, its
// bytes and its decoded snapshot; the new document shows in all six once its
// batch landed, and not before.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_document_commit_the_host_holds_answers_the_committed_document() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let before = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&before), Vec::<&str>::new(), "no save is in flight");

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;

    let during = committed_reads(&store, &runtime_id).await;
    assert!(!save.is_finished(), "the host still holds the save's batch");
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its save"
    );
    assert_eq!(
        differing(&during, &before),
        Vec::<&str>::new(),
        "these reads answered something other than the committed state during the save"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the document commit lands");
    let after = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &before),
        DOCUMENT_READS.to_vec(),
        "the new document shows once its batch landed"
    );
}

// A reader behind a store-wide read. A listing of every session waits for
// the store's gate whole while a save is with the host, and a call that
// takes the gate after it queues behind it. A read of the session being
// saved still answers the committed state at once: it takes no gate.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_save_the_host_holds_does_not_queue_behind_a_listing() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let before = committed_reads(&store, &runtime_id).await;

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            store
                .list_runtime_session_catalog_entries(meerkat_core::SessionFilter::default())
                .await
        })
    };
    // The listing is in the gate's queue: the store's record names it as the
    // call that waits to have the gate whole.
    let mut yields = 0;
    while store.whole_gate_calls_for_test().1 != Some("list_runtime_session_catalog_entries") {
        assert!(
            yields < 10_000 && !listing.is_finished(),
            "the listing waits for the gate whole behind the save"
        );
        yields += 1;
        tokio::task::yield_now().await;
    }

    let during = committed_reads(&store, &runtime_id).await;
    assert!(!save.is_finished(), "the host still holds the save's batch");
    assert!(
        !listing.is_finished(),
        "the listing still waits for the save"
    );
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited behind the listing or the save"
    );
    assert_eq!(differing(&during, &before), Vec::<&str>::new());

    release_commits(&host, &gate);
    save.await.unwrap().expect("the document commit lands");
    listing
        .await
        .unwrap()
        .expect("the listing answers after the save");
}

// A second save. The first save's batch landed, so a reader is told its
// document; the second save is with the host, and a reader is still told
// the first save's document, not the base and not the second.
#[tokio::test(start_paused = true)]
async fn a_read_during_a_second_save_answers_what_the_first_save_committed() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let at_the_base = committed_reads(&store, &runtime_id).await;

    session.push(Message::User(UserMessage::text("the first save")));
    store
        .commit_session_snapshot(&runtime_id, snapshot_of(&session))
        .await
        .expect("the first save lands");
    let after_the_first = committed_reads(&store, &runtime_id).await;
    assert!(
        differing(&after_the_first, &at_the_base).contains(&"load_whole_blob_store_authority"),
        "the first save changed the committed document"
    );

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the second save")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    let during = committed_reads(&store, &runtime_id).await;
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its second save"
    );
    assert_eq!(
        differing(&during, &after_the_first),
        Vec::<&str>::new(),
        "these reads answered something other than what the first save committed"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the second save lands");
}

// Durability control. What a reader was told during a held save is on the
// host: the process ends with the batch still held (it never lands), another
// opens over the same host, and every read answers there what the reader
// was told.
#[tokio::test(start_paused = true)]
async fn what_a_read_was_told_during_a_held_save_is_on_the_host_after_the_process_ends() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;

    let _gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    let during = committed_reads(&store, &runtime_id).await;
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its save"
    );

    // The process ends here, with the batch still held: it never lands.
    save.abort();
    let on_the_host = read_by_the_next_process(&host, realm, store, &runtime_id).await;
    assert_eq!(
        differing(&on_the_host, &during),
        Vec::<&str>::new(),
        "the host does not hold what these reads told the reader during the save"
    );
}

// A failed save. The host refuses the batch of a save. Its outcome is not
// the reader's to guess: from then on every read of the session answers the
// scope's refusal, as every call on it does, and none answers a state from
// before the save.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_save_failed_answers_the_refusal() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    host.faults.lock().unwrap().conflict = 1;
    release_commits(&host, &gate);
    save.await
        .unwrap()
        .expect_err("the host refused the save's batch");

    let after = committed_reads(&store, &runtime_id).await;
    let answered: Vec<&str> = after
        .iter()
        .filter(|(_, answer)| !answer.starts_with("refused: ScopeRefused"))
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(
        answered,
        Vec::<&str>::new(),
        "these reads answered something other than the scope's refusal after the failed save: \
         {after:?}"
    );
}

// The limit. A read outside the list waits for the save as before, and
// answers once the batch landed: the run's candidate, the session's input
// states as a whole, one input's state and one receipt (each with an
// argument of its own), and the ops lifecycle.
#[tokio::test(start_paused = true)]
async fn a_read_outside_the_list_still_waits_for_the_save() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let input_id = InputId::new();
    let input = StoredInputState::new_accepted(input_id.clone());
    store
        .persist_input_state(&runtime_id, &persistable(input))
        .await
        .expect("an input of the session");
    let run_id = RunId::new();

    let outside = |store: Arc<SpiRuntimeStore>| {
        let runtime_id = runtime_id.clone();
        let input_id = input_id.clone();
        let run_id = run_id.clone();
        async move {
            let mut reads = BTreeMap::new();
            reads.insert(
                "load_whole_blob_provisional_tail",
                told(store.load_whole_blob_provisional_tail(&runtime_id)).await,
            );
            reads.insert(
                "load_input_states",
                told(store.load_input_states(&runtime_id)).await,
            );
            reads.insert(
                "load_input_state",
                told(store.load_input_state(&runtime_id, &input_id)).await,
            );
            reads.insert(
                "load_boundary_receipt",
                told(store.load_boundary_receipt(&runtime_id, &run_id, 1)).await,
            );
            reads.insert(
                "load_ops_lifecycle",
                told(store.load_ops_lifecycle(&runtime_id)).await,
            );
            reads
        }
    };
    let before = outside(Arc::clone(&store)).await;
    assert_eq!(waited(&before), Vec::<&str>::new(), "no save is in flight");

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    let during = outside(Arc::clone(&store)).await;
    assert!(!save.is_finished(), "the host still holds the save's batch");
    assert_eq!(
        waited(&during),
        before.keys().copied().collect::<Vec<_>>(),
        "every read outside the list waits for the save"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the document commit lands");
    let after = outside(Arc::clone(&store)).await;
    assert_eq!(
        differing(&after, &before),
        Vec::<&str>::new(),
        "they answer as before once the batch landed"
    );
}

// A body that was not in memory. After a restart the body of a session that
// recovery need not act on stays on the host until its first use. That first
// read loads it under the scope's lock, as before; from then on a save of
// the session does not hold its readers back.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_loaded_after_a_restart_does_not_wait_for_its_next_save() {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&opened.1).await;
    let before = committed_reads(&opened.1, &runtime_id).await;

    let (realm, store) = reopen(&host, opened).await;
    let store = Arc::new(store);
    assert!(
        !store.runtime_loaded_for_test(&runtime_id.0).await,
        "the body stays on the host until its first use"
    );
    let first_use = committed_reads(&store, &runtime_id).await;
    assert_eq!(
        differing(&first_use, &before),
        Vec::<&str>::new(),
        "the first reads answer what the host holds"
    );
    assert!(store.runtime_loaded_for_test(&runtime_id.0).await);

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    let during = committed_reads(&store, &runtime_id).await;
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its save"
    );
    assert_eq!(differing(&during, &before), Vec::<&str>::new());

    release_commits(&host, &gate);
    save.await.unwrap().expect("the document commit lands");
    drop(realm);
}

// A body that left memory. An archived session's body leaves memory once
// its archive is durable. Its reads answer as before: the pinned ones (the
// catalog entry, the lifecycle record and its observation) without loading
// the body, and a read of the document after loading it again.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_body_left_memory_answers_as_before() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    session
        .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
        .expect("the terminal is set");
    store
        .commit_session_snapshot(&runtime_id, snapshot_of(&session))
        .await
        .expect("the archive");
    assert!(
        !store.runtime_loaded_for_test(&runtime_id.0).await,
        "an archived session's body leaves memory once its archive is durable"
    );

    assert_eq!(
        store
            .load_runtime_session_catalog_entry(&runtime_id)
            .await
            .expect("the catalog entry")
            .and_then(|entry| entry.lifecycle_terminal()),
        Some(SessionLifecycleTerminal::Archived)
    );
    assert!(
        store
            .load_machine_lifecycle_record(&runtime_id)
            .await
            .expect("the lifecycle record")
            .is_some()
    );
    assert!(
        !store.runtime_loaded_for_test(&runtime_id.0).await,
        "the pinned reads load no body"
    );
    assert!(
        store
            .load_whole_blob_store_authority(&runtime_id)
            .await
            .expect("the stored authority")
            .is_some(),
        "the document's authority is read from the host again"
    );
    assert!(store.runtime_loaded_for_test(&runtime_id.0).await);
}

// ---------------------------------------------------------------------
// A session nobody read between two of its saves, saves of other kinds, and
// a realm lost during a save.

// No read between two saves. A run's saves follow each other with no read
// in between, so what a reader is told during a save cannot depend on an
// earlier read of the session. A reader is told the base; a save lands and
// nothing reads the session; its next save is with the host. The reads
// answer at once what the save that landed committed: not the base, and
// exactly what the host holds, as the next process over it reads.
#[tokio::test(start_paused = true)]
async fn a_read_during_a_save_answers_the_save_that_landed_before_it_with_no_read_in_between() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let at_the_base = committed_reads(&store, &runtime_id).await;

    session.push(Message::User(UserMessage::text("the save that lands")));
    store
        .commit_session_snapshot(&runtime_id, snapshot_of(&session))
        .await
        .expect("the first save lands");
    // Nothing reads the session here.
    let _gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the save the host holds")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;

    let during = committed_reads(&store, &runtime_id).await;
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its save"
    );
    assert_eq!(
        differing(&during, &at_the_base),
        DOCUMENT_READS.to_vec(),
        "the reads answer the document of the save that landed, not the base"
    );
    save.abort();
    let on_the_host = read_by_the_next_process(&host, realm, store, &runtime_id).await;
    assert_eq!(
        differing(&on_the_host, &during),
        Vec::<&str>::new(),
        "the host does not hold what these reads told the reader during the save"
    );
}

// The same for the reads that answer the runtime's lifecycle: the save that
// lands is a lifecycle commit (the runtime retires), nothing reads the
// session, and its next save is with the host.
#[tokio::test(start_paused = true)]
async fn a_read_during_a_save_answers_the_lifecycle_commit_that_landed_before_it() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let at_the_base = committed_reads(&store, &runtime_id).await;

    store
        .commit_machine_lifecycle(
            &runtime_id,
            scan_contract::ended_lifecycle(RuntimeState::Retired),
            &[],
        )
        .await
        .expect("the lifecycle commit lands");
    // Nothing reads the session here.
    let _gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the save the host holds")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;

    let during = committed_reads(&store, &runtime_id).await;
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its save"
    );
    assert_eq!(
        differing(&during, &at_the_base),
        LIFECYCLE_READS.to_vec(),
        "the reads answer the lifecycle that landed, not the base"
    );
    save.abort();
    let on_the_host = read_by_the_next_process(&host, realm, store, &runtime_id).await;
    assert_eq!(
        differing(&on_the_host, &during),
        Vec::<&str>::new(),
        "the host does not hold what these reads told the reader during the save"
    );
}

// A lifecycle commit the host holds. The runtime retires, and the batch of
// that commit is with the host. The reads that answer the lifecycle (its
// record, its observation, the catalog entry, which carries the runtime's
// state, and the resume observation, which carries both) answer the
// lifecycle before it, at once; the retired one shows in the four once the
// batch landed, and not before.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_lifecycle_commit_the_host_holds_answers_the_one_before_it() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (_session, runtime_id, _base) = committed_session(&store).await;
    let before = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&before), Vec::<&str>::new(), "no save is in flight");

    let gate = hold_commits(&host);
    let save = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        start_save(&host, async move {
            store
                .commit_machine_lifecycle(
                    &runtime_id,
                    scan_contract::ended_lifecycle(RuntimeState::Retired),
                    &[],
                )
                .await
        })
        .await
    };
    let during = committed_reads(&store, &runtime_id).await;
    assert!(
        !save.is_finished(),
        "the host still holds the commit's batch"
    );
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its lifecycle commit"
    );
    assert_eq!(
        differing(&during, &before),
        Vec::<&str>::new(),
        "these reads answered something other than the committed state during the commit"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the lifecycle commit lands");
    let after = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &before),
        LIFECYCLE_READS.to_vec(),
        "the retired lifecycle shows once its batch landed"
    );
}

// A delete the host holds. The session has only its committed document, so
// clearing that document deletes the session's scope. While the host holds
// the batch a reader is told the committed session, at once. Once it landed
// every read answers that there is none, and so does the next process over
// the host.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_delete_the_host_holds_answers_the_session_and_none_after() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let mut session = meerkat_core::Session::new();
    session.push(Message::User(UserMessage::text("the committed base")));
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    store
        .commit_session_snapshot(&runtime_id, snapshot_of(&session))
        .await
        .expect("the committed base");
    let before = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&before), Vec::<&str>::new(), "no save is in flight");

    let gate = hold_commits(&host);
    let save = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        start_save(&host, async move {
            store.clear_session_snapshot(&runtime_id).await
        })
        .await
    };
    let during = committed_reads(&store, &runtime_id).await;
    assert!(
        !save.is_finished(),
        "the host still holds the delete's batch"
    );
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its delete"
    );
    assert_eq!(
        differing(&during, &before),
        Vec::<&str>::new(),
        "these reads answered something other than the committed session during the delete"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the delete lands");
    let after = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &before),
        DOCUMENT_READS.to_vec(),
        "the session is gone once its delete landed"
    );
    for read in [
        "load_committed_whole_blob_bytes",
        "load_committed_whole_blob_snapshot",
        "load_runtime_session_catalog_entry",
        "load_session_boundary_authority",
        "load_whole_blob_store_authority",
    ] {
        assert_eq!(
            after[read], "None",
            "{read} answers that there is no session"
        );
    }
    let on_the_host = read_by_the_next_process(&host, realm, store, &runtime_id).await;
    assert_eq!(
        differing(&on_the_host, &after),
        Vec::<&str>::new(),
        "the host still holds something of the deleted session"
    );
}

// A delete of one entry the host holds: the session's catalog entry. A
// reader is told the entry until the batch landed, and none after it.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_catalog_entry_delete_the_host_holds_answers_the_entry() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (_session, runtime_id, _base) = committed_session(&store).await;
    let before = committed_reads(&store, &runtime_id).await;

    let gate = hold_commits(&host);
    let save = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        start_save(&host, async move {
            store
                .delete_runtime_session_catalog_entry(&runtime_id)
                .await
        })
        .await
    };
    let during = committed_reads(&store, &runtime_id).await;
    assert!(
        !save.is_finished(),
        "the host still holds the delete's batch"
    );
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for the delete of its catalog entry"
    );
    assert_eq!(
        differing(&during, &before),
        Vec::<&str>::new(),
        "these reads answered something other than the committed state during the delete"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the delete lands");
    let after = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &before),
        vec![
            "load_runtime_session_catalog_entry",
            "load_session_resume_observation",
        ],
        "the entry is gone once its delete landed"
    );
    assert_eq!(after["load_runtime_session_catalog_entry"], "None");
}

// An archive the host holds. The save that archives the session is with the
// host. A reader is told the session as it was before the archive, at once.
// Once the batch landed the session's body has left memory, as an archived
// session's does, and its reads answer the archive: the pinned ones without
// the body, the document after loading it again.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_archive_the_host_holds_answers_the_session_before_it() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let before = committed_reads(&store, &runtime_id).await;

    let gate = hold_commits(&host);
    session
        .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
        .expect("the terminal is set");
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    let during = committed_reads(&store, &runtime_id).await;
    assert!(
        !save.is_finished(),
        "the host still holds the archive's batch"
    );
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for its archive"
    );
    assert_eq!(
        differing(&during, &before),
        Vec::<&str>::new(),
        "these reads answered something other than the session before its archive"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the archive lands");
    assert!(
        !store.runtime_loaded_for_test(&runtime_id.0).await,
        "an archived session's body leaves memory once its archive is durable"
    );
    assert_eq!(
        store
            .load_runtime_session_catalog_entry(&runtime_id)
            .await
            .expect("the catalog entry")
            .and_then(|entry| entry.lifecycle_terminal()),
        Some(SessionLifecycleTerminal::Archived),
        "the archive shows once its batch landed"
    );
    assert!(
        !store.runtime_loaded_for_test(&runtime_id.0).await,
        "the pinned read loads no body"
    );
    let after = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &before),
        DOCUMENT_READS.to_vec(),
        "the archived document shows once its batch landed"
    );
}

// The realm is lost while a save is with the host. Every call refuses on a
// realm that lost its fence, and a read of the list refuses with them: none
// answers a state it was told before.
#[tokio::test(start_paused = true)]
async fn a_read_during_a_held_save_refuses_once_the_realm_lost_its_fence() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    let _ = realm.poison_all("a row's loss of the fence".to_string());
    let during = committed_reads(&store, &runtime_id).await;
    assert!(
        during
            .values()
            .all(|answer| answer.starts_with("refused: RealmRefused")),
        "every read answers the realm's refusal: {during:?}"
    );
    release_commits(&host, &gate);
    let _ = save.await;
}

// ---------------------------------------------------------------------
// The other half of a save, what a crash leaves, and a session whose reads
// still wait.

// The host has applied the save's batch and its answer has not reached
// Core, which cannot know that the batch was applied. A reader is told the
// state before the save, at once: a state the host held, and one the
// session's own save has just replaced there. Once the save's call has
// returned, the reads answer the save's state, and so does the next process
// over the host.
#[tokio::test(start_paused = true)]
async fn a_read_while_the_host_keeps_the_answer_of_an_applied_save_answers_the_state_before_it() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let before = committed_reads(&store, &runtime_id).await;

    let gate = apply_and_keep_the_answer(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_applied_document_commit(&host, &store, &runtime_id, &session).await;
    let during = committed_reads(&store, &runtime_id).await;
    assert!(
        !save.is_finished(),
        "the host still keeps the save's answer"
    );
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these reads of the session waited for the answer of its save"
    );
    assert_eq!(
        differing(&during, &before),
        Vec::<&str>::new(),
        "these reads answered something other than the state before the save"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the save's answer arrives");
    let after = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &before),
        DOCUMENT_READS.to_vec(),
        "the save's state shows once its call has returned"
    );
    let on_the_host = read_by_the_next_process(&host, realm, store, &runtime_id).await;
    assert_eq!(
        differing(&on_the_host, &after),
        Vec::<&str>::new(),
        "the host does not hold the save's state"
    );
}

// What a crash leaves. After a crash the host holds the state the last read
// reported or a later one, never an older one. Three crashes: the save's
// batch had not reached the host, and it holds what the read reported; the
// host had applied the batch and kept its answer, and it holds the save's
// state; a save began after the read, and it holds that save's state.
#[tokio::test(start_paused = true)]
async fn after_a_crash_the_host_holds_what_the_last_read_reported_or_a_later_state() {
    // The save's batch had not reached the host.
    {
        let host = Arc::new(TestHost::new());
        let (realm, store) = open_shared(&host).await;
        let (mut session, runtime_id, _base) = committed_session(&store).await;
        let _gate = hold_commits(&host);
        session.push(Message::User(UserMessage::text("the next turn")));
        let save = start_document_commit(&host, &store, &runtime_id, &session).await;
        let reported = committed_reads(&store, &runtime_id).await;
        assert_eq!(waited(&reported), Vec::<&str>::new());
        save.abort();
        let on_the_host = read_by_the_next_process(&host, realm, store, &runtime_id).await;
        assert_eq!(
            differing(&on_the_host, &reported),
            Vec::<&str>::new(),
            "the batch never reached the host: it holds what the read reported"
        );
    }
    // The host had applied the batch and kept its answer.
    {
        let host = Arc::new(TestHost::new());
        let (realm, store) = open_shared(&host).await;
        let (mut session, runtime_id, _base) = committed_session(&store).await;
        let _gate = apply_and_keep_the_answer(&host);
        session.push(Message::User(UserMessage::text("the next turn")));
        let save = start_applied_document_commit(&host, &store, &runtime_id, &session).await;
        let reported = committed_reads(&store, &runtime_id).await;
        assert_eq!(waited(&reported), Vec::<&str>::new());
        save.abort();
        let restarted = the_next_process(&host, realm, store).await;
        assert_eq!(
            differing(&committed_reads(&restarted, &runtime_id).await, &reported),
            DOCUMENT_READS.to_vec(),
            "the host had applied the batch: it holds a later state than the read reported"
        );
        assert_eq!(
            committed_messages(&restarted, &runtime_id).await,
            session.messages().len(),
            "that later state is the save's"
        );
    }
    // A save began after the read.
    {
        let host = Arc::new(TestHost::new());
        let (realm, store) = open_shared(&host).await;
        let (mut session, runtime_id, _base) = committed_session(&store).await;
        let reported = committed_reads(&store, &runtime_id).await;
        assert_eq!(waited(&reported), Vec::<&str>::new());
        let _gate = apply_and_keep_the_answer(&host);
        session.push(Message::User(UserMessage::text("the next turn")));
        let save = start_applied_document_commit(&host, &store, &runtime_id, &session).await;
        save.abort();
        let restarted = the_next_process(&host, realm, store).await;
        assert_eq!(
            differing(&committed_reads(&restarted, &runtime_id).await, &reported),
            DOCUMENT_READS.to_vec(),
            "a save began after the read: the host holds a later state than the read reported"
        );
        assert_eq!(
            committed_messages(&restarted, &runtime_id).await,
            session.messages().len(),
            "that later state is the save's"
        );
    }
}

// A session whose reads still wait for a save. The documents of a session
// at rest are saved whole: its body was not in memory when that call took
// its scope, so the call loads it and no committed state of it is at hand
// for a reader. Its reads wait for the save as they did before, and answer
// the session once the save has landed.
#[tokio::test(start_paused = true)]
async fn a_session_whose_documents_are_being_saved_whole_is_read_after_that_save() {
    let host = Arc::new(TestHost::new());
    host.declare_segmented_documents(true);
    let opened = open(&host).await;
    let (_session, runtime_id, _base) = committed_session(&opened.1).await;
    let before = committed_reads(&opened.1, &runtime_id).await;
    host.declare_segmented_documents(false);
    let (_realm, store) = reopen(&host, opened).await;
    let store = Arc::new(store);
    assert!(
        !store.runtime_loaded_for_test(&runtime_id.0).await,
        "the body stays on the host until its first use"
    );

    let gate = hold_commits(&host);
    let save = {
        let store = Arc::clone(&store);
        start_save(
            &host,
            async move { store.save_session_documents_whole().await },
        )
        .await
    };
    let during = committed_reads(&store, &runtime_id).await;
    assert!(!save.is_finished(), "the host still holds the save's batch");
    assert_eq!(
        waited(&during),
        COMMITTED_READS.to_vec(),
        "every read of the session waits for the save of its documents"
    );

    release_commits(&host, &gate);
    let report = save.await.unwrap().expect("the documents are saved whole");
    assert_eq!(report.saved, vec![runtime_id.clone()]);
    let after = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &before),
        Vec::<&str>::new(),
        "the session reads as it did before its documents were saved whole"
    );
}

mod committed_view;
