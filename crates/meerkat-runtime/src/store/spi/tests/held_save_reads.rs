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
use crate::store::{
    PreparedWholeBlobProvisionalTail, SerializedSessionSnapshot, WholeBlobStoreAuthority,
};

/// How long a read may take before a row calls it a wait. The rows run on a
/// paused clock, so a read that answers takes none of it.
const AT_ONCE: Duration = Duration::from_secs(1);

/// What a read that did not answer within [`AT_ONCE`] is recorded as.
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
/// within [`AT_ONCE`].
async fn told<T: std::fmt::Debug>(
    read: impl std::future::Future<Output = Result<T, RuntimeStoreError>>,
) -> String {
    match tokio::time::timeout(AT_ONCE, read).await {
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

/// Wait until the host has one more commit than `sent`: the save's batch is
/// with the host, held at its gate.
pub(super) async fn until_the_batch_is_with_the_host(host: &TestHost, sent: u64) {
    while host.commits_started.load(Ordering::Acquire) == sent {
        tokio::task::yield_now().await;
    }
}

/// Start a save that replaces the session's committed document with
/// `session`, and wait until its batch is with the host.
pub(super) async fn start_document_commit(
    host: &TestHost,
    store: &Arc<SpiRuntimeStore>,
    runtime_id: &LogicalRuntimeId,
    session: &meerkat_core::Session,
) -> tokio::task::JoinHandle<Result<(), RuntimeStoreError>> {
    let sent = host.commits_started.load(Ordering::Acquire);
    let save = {
        let store = Arc::clone(store);
        let runtime_id = runtime_id.clone();
        let snapshot = snapshot_of(session);
        tokio::spawn(async move { store.commit_session_snapshot(&runtime_id, snapshot).await })
    };
    until_the_batch_is_with_the_host(host, sent).await;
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
    let sent = host.commits_started.load(Ordering::Acquire);
    session.push(Message::User(UserMessage::text("the run's second round")));
    let save = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        let prepared =
            PreparedWholeBlobProvisionalTail::prepare_from_session(base, run_id, 2, &session)
                .unwrap();
        tokio::spawn(async move {
            store
                .write_prepared_whole_blob_provisional_tail(&runtime_id, prepared)
                .await
        })
    };
    until_the_batch_is_with_the_host(&host, sent).await;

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
// its boundary authority, its resume observation, its bytes and its decoded
// snapshot; the new document shows in all five once its batch landed, and
// not before.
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
        vec![
            "load_committed_whole_blob_bytes",
            "load_committed_whole_blob_snapshot",
            "load_session_boundary_authority",
            "load_session_resume_observation",
            "load_whole_blob_store_authority",
        ],
        "the new document shows once its batch landed"
    );
}

// A reader behind a store-wide read. A listing over every session waits for
// the store's gate while a save is with the host. A read of the session
// being saved still answers the committed state at once: it does not queue
// behind the listing either.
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
        tokio::spawn(async move { store.list_runtime_delivery_authorities().await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(!listing.is_finished(), "the listing waits for the save");

    let during = committed_reads(&store, &runtime_id).await;
    assert!(!save.is_finished(), "the host still holds the save's batch");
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

    // The process ends here: the caller of the save is gone, and so are the
    // store and the realm. The batch stays held and never lands.
    save.abort();
    drop(store);
    drop(realm);
    host.expire_lease();
    *host.commit_gate.lock().unwrap() = None;
    let (_realm, restarted) = open_shared(&host).await;
    let on_the_host = committed_reads(&restarted, &runtime_id).await;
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
