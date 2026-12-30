//! A read of a session whose save is with the host.
//!
//! A save changes the adapter's memory first and holds the session's scope
//! until its batch settled. These rows hold a save's batch at the host and
//! read the same session meanwhile. The reads a session read makes answer
//! the committed state, the state the host holds, at once; a read outside
//! that list still waits for the batch. A session at rest, whose body is on
//! the host when its save begins, answers its status at once and its
//! document once the save has loaded the body.

use meerkat_core::SessionLifecycleTerminal;
use meerkat_core::lifecycle::RunId;
use meerkat_core::types::{Message, UserMessage};

use super::*;
use crate::store::memory::journal_image::BOOT_FACTS_KEY;
use crate::store::recovery_obligation::scan_contract;
use crate::store::{
    ContinuationKeyBinding, KeyedRuntimeDeliveryCasOutcome, PreparedWholeBlobProvisionalTail,
    RuntimeDeliveryAuthorityRecord, RuntimeDeliveryStoreRecord, SerializedSessionSnapshot,
    WholeBlobStoreAuthority,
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
        Ok(answer) => text_of(answer),
        Err(_) => WAITED.to_string(),
    }
}

/// A store read's answer as text.
fn text_of<T: std::fmt::Debug>(answer: Result<T, RuntimeStoreError>) -> String {
    match answer {
        Ok(value) => format!("{value:?}"),
        Err(error) => format!("refused: {error:?}"),
    }
}

/// A committed snapshot as text that two reads of one document share: what
/// is stored, the document's bytes and its store authority. The session the
/// read decoded from those bytes also holds state of its own process (the
/// stamp of its transcript buffer, which every decode draws anew), so the
/// snapshot's `Debug` text differs from one read to the next.
fn snapshot_text(snapshot: &crate::store::CommittedWholeBlobSnapshot) -> String {
    format!(
        "bytes {} authority {:?}",
        String::from_utf8_lossy(snapshot.bytes()),
        snapshot.authority()
    )
}

/// What the read `name` of [`COMMITTED_READS`] answers for one session, as
/// text, however long it takes.
pub(super) async fn answer_of(
    store: &SpiRuntimeStore,
    id: &LogicalRuntimeId,
    name: &'static str,
) -> String {
    match name {
        "load_committed_whole_blob_bytes" => text_of(
            store
                .session_authority_ops()
                .load_committed_whole_blob_bytes(id)
                .await,
        ),
        "load_committed_whole_blob_snapshot" => text_of(
            store
                .load_committed_whole_blob_snapshot(id)
                .await
                .map(|snapshot| snapshot.as_ref().map(snapshot_text)),
        ),
        "load_machine_lifecycle_record" => text_of(store.load_machine_lifecycle_record(id).await),
        "load_runtime_session_catalog_entry" => {
            text_of(store.load_runtime_session_catalog_entry(id).await)
        }
        "load_session_boundary_authority" => {
            text_of(store.load_session_boundary_authority(id).await)
        }
        "load_session_resume_observation" => {
            text_of(store.load_session_resume_observation(id).await)
        }
        "load_whole_blob_store_authority" => {
            text_of(store.load_whole_blob_store_authority(id).await)
        }
        "observe_machine_lifecycle" => text_of(store.observe_machine_lifecycle(id).await),
        other => panic!("{other} is not a read of the list"),
    }
}

/// The reads `names` of [`COMMITTED_READS`] of one session, one after the
/// other, each by its method name with what it answered: [`WAITED`] when it
/// did not answer within [`AT_ONCE`], or only after the paused clock moved.
async fn reads_of(
    store: &SpiRuntimeStore,
    id: &LogicalRuntimeId,
    names: &[&'static str],
) -> BTreeMap<&'static str, String> {
    let mut reads = BTreeMap::new();
    for &name in names {
        let started = tokio::time::Instant::now();
        let answer = tokio::time::timeout(AT_ONCE, answer_of(store, id, name)).await;
        let answer = match answer {
            Ok(answer) if tokio::time::Instant::now() == started => answer,
            _ => WAITED.to_string(),
        };
        reads.insert(name, answer);
    }
    reads
}

/// The reads of [`COMMITTED_READS`] of one session, each by its method name
/// with what it answered.
pub(super) async fn committed_reads(
    store: &SpiRuntimeStore,
    id: &LogicalRuntimeId,
) -> BTreeMap<&'static str, String> {
    reads_of(store, id, &COMMITTED_READS).await
}

/// Start the read `name` of [`COMMITTED_READS`] on a task of its own, for a
/// row that lets it wait: the task answers what the read answered, as text.
fn start_read(
    store: &Arc<SpiRuntimeStore>,
    id: &LogicalRuntimeId,
    name: &'static str,
) -> tokio::task::JoinHandle<String> {
    let (store, id) = (Arc::clone(store), id.clone());
    tokio::spawn(async move { answer_of(&store, &id, name).await })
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

/// The reads of the list that answer a session's status: its catalog entry,
/// its lifecycle record and what that record observes. Memory holds what
/// they answer for every session of the realm, loaded or not.
const STATUS_READS: [&str; 3] = [
    "load_machine_lifecycle_record",
    "load_runtime_session_catalog_entry",
    "observe_machine_lifecycle",
];

/// The reads of the list that answer from a session's body: the document,
/// its two authorities and the resume observation, which carries one of
/// them. Memory holds the body only once it was loaded from the host.
const BODY_READS: [&str; 5] = [
    "load_committed_whole_blob_bytes",
    "load_committed_whole_blob_snapshot",
    "load_session_boundary_authority",
    "load_session_resume_observation",
    "load_whole_blob_store_authority",
];

/// Hold every read of a session's rows at the host from now on (the read
/// that loads a body, and the fold of a session's rows), and answer the gate
/// that lets one through.
fn hold_body_reads(host: &TestHost) -> Arc<tokio::sync::Notify> {
    let gate = Arc::new(tokio::sync::Notify::new());
    *host.session_read_gate.lock().unwrap() = Some(Arc::clone(&gate));
    gate
}

/// Let the held read of a session's rows through, and every later one.
fn release_body_reads(host: &TestHost, gate: &tokio::sync::Notify) {
    *host.session_read_gate.lock().unwrap() = None;
    gate.notify_one();
}

/// Wait until the host has one more read of a session's rows than `read`:
/// `call` has the session's scope, and its read of the session's body is
/// with the host, held at its gate. A call that ended before that fails the
/// row with its outcome.
async fn until_the_body_read_is_with_the_host<T: std::fmt::Debug>(
    host: &TestHost,
    read: u64,
    call: &mut tokio::task::JoinHandle<Result<T, RuntimeStoreError>>,
) {
    while host.session_reads_started.load(Ordering::Acquire) == read {
        if call.is_finished() {
            let outcome = call.await;
            panic!("the call ended before it read the session's body: {outcome:?}");
        }
        tokio::task::yield_now().await;
    }
}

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

// ---------------------------------------------------------------------
// A session at rest: committed by an earlier process, its body on the host
// in this one until a call loads it. After a restart that is the state of
// every session recovery need not act on. A call that needs the body loads
// it under the session's scope, and a save does so before it sends its
// batch: the host is asked for the body, then for the batch.

/// How the process that committed the session left it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Left {
    /// As any save leaves it.
    AsSaved,
    /// With its documents as segments, on a host that then withdrew the
    /// segmented layout.
    Segmented,
    /// With boot facts pinned as a writer pinned them before the ops
    /// lifecycle's work was folded into them: the obligation scan lists
    /// such a session as holding work until its next commit.
    BeforeTheOpsFold,
    /// Damaged: its rows on the host hold its stored authority and not its
    /// document.
    WithoutItsDocument,
    /// Damaged: its rows on the host hold its document and not its stored
    /// authority.
    WithoutItsAuthority,
}

/// A session at rest in a process that has not loaded it.
struct AtRest {
    host: Arc<TestHost>,
    realm: Arc<SpiRealm>,
    store: Arc<SpiRuntimeStore>,
    session: meerkat_core::Session,
    runtime_id: LogicalRuntimeId,
    /// What the reads of the list answered in the process that committed
    /// the session: its committed state.
    committed: BTreeMap<&'static str, String>,
}

/// A call on a session at rest, started with the host holding the read of
/// the session's body and, after it, the call's batch.
struct HeldAtRest<T> {
    call: tokio::task::JoinHandle<Result<T, RuntimeStoreError>>,
    body_reads: Arc<tokio::sync::Notify>,
    commits: Arc<tokio::sync::Notify>,
    /// The host's count of commits before the call.
    sent: u64,
}

impl AtRest {
    async fn open(left: Left) -> Self {
        let host = Arc::new(TestHost::new());
        host.declare_segmented_documents(left == Left::Segmented);
        let opened = open(&host).await;
        let (session, runtime_id, _base) = committed_session(&opened.1).await;
        let committed = committed_reads(&opened.1, &runtime_id).await;
        assert_eq!(
            waited(&committed),
            Vec::<&str>::new(),
            "no save is in flight"
        );
        if left == Left::BeforeTheOpsFold {
            // The folded form ends with one line break; the earlier form is
            // the same facts without it.
            let image = opened.1.export_runtime_for_test(&runtime_id.0).await;
            let mut facts = Vec::clone(
                image
                    .get(BOOT_FACTS_KEY)
                    .expect("the session's pinned boot facts"),
            );
            assert_eq!(
                facts.pop(),
                Some(b'\n'),
                "the folded form ends with its marker"
            );
            commit_one(
                &opened.0,
                &ScopeId::new(crate::store::spi::RUNTIME_FAMILY, runtime_id.0.clone()),
                ScopeDelta::Changes(vec![(BOOT_FACTS_KEY.into(), Some(Arc::new(facts)))]),
            )
            .await
            .expect("the boot facts are pinned in the earlier form");
        }
        let missing = match left {
            Left::WithoutItsDocument => Some("ss"),
            Left::WithoutItsAuthority => Some("sa"),
            Left::AsSaved | Left::Segmented | Left::BeforeTheOpsFold => None,
        };
        if let Some(entry) = missing {
            commit_one(
                &opened.0,
                &ScopeId::new(crate::store::spi::RUNTIME_FAMILY, runtime_id.0.clone()),
                ScopeDelta::Changes(vec![(entry.into(), None)]),
            )
            .await
            .expect("the entry leaves the host");
        }
        host.declare_segmented_documents(false);
        let (realm, store) = reopen(&host, opened).await;
        let store = Arc::new(store);
        assert!(
            !store.runtime_loaded_for_test(&runtime_id.0).await,
            "the body stays on the host until a call loads it"
        );
        Self {
            host,
            realm,
            store,
            session,
            runtime_id,
            committed,
        }
    }

    /// Start `call` with the host holding every read of a session's rows
    /// and every commit, and wait until the host holds the read of the
    /// session's body that `call` makes.
    async fn start<T: std::fmt::Debug + Send + 'static>(
        &self,
        call: impl std::future::Future<Output = Result<T, RuntimeStoreError>> + Send + 'static,
    ) -> HeldAtRest<T> {
        let body_reads = hold_body_reads(&self.host);
        let commits = hold_commits(&self.host);
        let read = self.host.session_reads_started.load(Ordering::Acquire);
        let sent = self.host.commits_started.load(Ordering::Acquire);
        let mut call = tokio::spawn(call);
        until_the_body_read_is_with_the_host(&self.host, read, &mut call).await;
        assert_eq!(
            self.host.commits_started.load(Ordering::Acquire),
            sent,
            "no batch is sent before the body is read"
        );
        HeldAtRest {
            call,
            body_reads,
            commits,
            sent,
        }
    }

    /// The save of the session's next turn: a document commit.
    fn document_commit(
        &mut self,
    ) -> impl std::future::Future<Output = Result<(), RuntimeStoreError>> + Send + 'static {
        self.session
            .push(Message::User(UserMessage::text("the next turn")));
        let store = Arc::clone(&self.store);
        let runtime_id = self.runtime_id.clone();
        let snapshot = snapshot_of(&self.session);
        async move { store.commit_session_snapshot(&runtime_id, snapshot).await }
    }

    /// The commit that retires the session's runtime: a lifecycle commit.
    fn lifecycle_commit(
        &self,
    ) -> impl std::future::Future<Output = Result<(), RuntimeStoreError>> + Send + 'static {
        let store = Arc::clone(&self.store);
        let runtime_id = self.runtime_id.clone();
        async move {
            store
                .commit_machine_lifecycle(
                    &runtime_id,
                    scan_contract::ended_lifecycle(RuntimeState::Retired),
                    &[],
                )
                .await
        }
    }

    /// The save of every session's documents whole.
    fn whole_document_save(
        &self,
    ) -> impl std::future::Future<
        Output = Result<crate::store::spi::WholeDocumentsReport, RuntimeStoreError>,
    > + Send
    + 'static {
        let store = Arc::clone(&self.store);
        async move { store.save_session_documents_whole().await }
    }

    /// Let the host answer the read of the body, and wait until the batch
    /// of `held`'s call is with the host: the body is in memory by then.
    async fn until_the_host_holds_the_batch<T: std::fmt::Debug>(&self, held: &mut HeldAtRest<T>) {
        release_body_reads(&self.host, &held.body_reads);
        until_the_batch_is_with_the_host(&self.host, held.sent, &mut held.call).await;
    }

    /// Let the host answer the batch, and wait for the call's answer.
    async fn land<T: std::fmt::Debug>(&self, held: HeldAtRest<T>) -> T {
        release_commits(&self.host, &held.commits);
        held.call
            .await
            .expect("the call's task")
            .expect("the call lands")
    }

    /// The reads of the session's status answer at once, and answer its
    /// committed state.
    async fn status_answers_the_committed_state(&self, when: &str) {
        let status = reads_of(&self.store, &self.runtime_id, &STATUS_READS).await;
        assert_eq!(
            waited(&status),
            Vec::<&str>::new(),
            "these status reads of the session waited {when}"
        );
        assert_eq!(
            differing(&status, &self.committed),
            Vec::<&str>::new(),
            "these status reads answered something other than the committed state {when}"
        );
    }

    /// The status's half of a save of a session at rest, from the moment
    /// the host holds the read of the body: the status reads answer the
    /// committed state at once while the host holds that read, and again
    /// while it holds the save's batch.
    async fn the_status_answers_during_the_load_and_during_the_batch<T: std::fmt::Debug>(
        &self,
        held: &mut HeldAtRest<T>,
    ) {
        self.status_answers_the_committed_state("while the host held the read of its body")
            .await;
        assert!(!held.call.is_finished());
        self.until_the_host_holds_the_batch(held).await;
        self.status_answers_the_committed_state("while the host held the save's batch")
            .await;
        assert!(
            !held.call.is_finished(),
            "the host still holds the save's batch"
        );
    }

    /// The document's half of a save of a session at rest, from the moment
    /// the host holds the read of the body. A read built from the body
    /// waits while the body is on the host. Once the body is in memory, with
    /// the save's batch at the host, the reads begun during the load answer
    /// the committed state, and so does every read begun then: none waits
    /// for the batch.
    async fn the_body_reads_wait_for_the_load_and_not_for_the_batch<T: std::fmt::Debug>(
        &self,
        held: &mut HeldAtRest<T>,
    ) {
        let begun_during_the_load: Vec<(&'static str, tokio::task::JoinHandle<String>)> =
            BODY_READS
                .iter()
                .map(|&name| (name, start_read(&self.store, &self.runtime_id, name)))
                .collect();
        tokio::time::sleep(AT_ONCE).await;
        for (name, read) in &begun_during_the_load {
            assert!(
                !read.is_finished(),
                "{name} answered while the session's body was on the host"
            );
        }

        self.until_the_host_holds_the_batch(held).await;
        let the_body_is_in = tokio::time::Instant::now();
        for (name, read) in begun_during_the_load {
            let answer = tokio::time::timeout(AT_ONCE, read)
                .await
                .unwrap_or_else(|_| {
                    panic!("{name}, begun while the body loaded, waited for the save's batch")
                })
                .expect("the read's task");
            assert_eq!(
                answer, self.committed[name],
                "{name}, begun while the body loaded"
            );
        }
        let during = committed_reads(&self.store, &self.runtime_id).await;
        assert_eq!(
            tokio::time::Instant::now(),
            the_body_is_in,
            "a read took time once the body was in memory"
        );
        assert!(
            !held.call.is_finished(),
            "the host still holds the save's batch"
        );
        assert_eq!(
            waited(&during),
            Vec::<&str>::new(),
            "these reads of the session waited for the save's batch"
        );
        assert_eq!(
            differing(&during, &self.committed),
            Vec::<&str>::new(),
            "these reads answered something other than the committed state during the save"
        );
    }
}

// The status of a session at rest whose save begins. Memory holds what the
// status reads answer for every session, loaded or not, so they answer the
// state before the save at once: while the host holds the read of the body
// the save loads, and while it holds the save's batch. A document commit and
// a lifecycle commit alike.
#[tokio::test(start_paused = true)]
async fn the_status_of_a_session_at_rest_answers_while_its_save_loads_its_body_and_while_the_host_holds_the_batch()
 {
    let mut at_rest = AtRest::open(Left::AsSaved).await;
    let commit = at_rest.document_commit();
    let mut held = at_rest.start(commit).await;
    at_rest
        .the_status_answers_during_the_load_and_during_the_batch(&mut held)
        .await;
    at_rest.land(held).await;
    let after = committed_reads(&at_rest.store, &at_rest.runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &at_rest.committed),
        DOCUMENT_READS.to_vec(),
        "the new document shows once its batch landed"
    );

    let at_rest = AtRest::open(Left::AsSaved).await;
    let mut held = at_rest.start(at_rest.lifecycle_commit()).await;
    at_rest
        .the_status_answers_during_the_load_and_during_the_batch(&mut held)
        .await;
    at_rest.land(held).await;
    let after = committed_reads(&at_rest.store, &at_rest.runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &at_rest.committed),
        LIFECYCLE_READS.to_vec(),
        "the retired lifecycle shows once its batch landed"
    );
}

// The document of a session at rest whose save begins. A read built from
// the body cannot answer while the body is on the host: it waits for the
// load, as a read of a session at rest always did. It does not wait for the
// save's batch: once the body is in memory the reads begun during the load
// answer the state before the save, and so does every read begun then,
// while the host still holds the batch.
#[tokio::test(start_paused = true)]
async fn a_read_of_the_document_of_a_session_at_rest_waits_for_the_load_of_its_body_and_not_for_the_batch()
 {
    let mut at_rest = AtRest::open(Left::AsSaved).await;
    let commit = at_rest.document_commit();
    let mut held = at_rest.start(commit).await;
    at_rest
        .the_body_reads_wait_for_the_load_and_not_for_the_batch(&mut held)
        .await;
    at_rest.land(held).await;
    let after = committed_reads(&at_rest.store, &at_rest.runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &at_rest.committed),
        DOCUMENT_READS.to_vec(),
        "the new document shows once its batch landed"
    );
}

// The same two for the save of a session's documents whole, which takes the
// session's scope without its body and reads the session's rows, then loads
// the body and sends one batch. First the status.
#[tokio::test(start_paused = true)]
async fn the_status_of_a_session_at_rest_answers_while_its_documents_are_saved_whole() {
    let at_rest = AtRest::open(Left::Segmented).await;
    let mut held = at_rest.start(at_rest.whole_document_save()).await;
    at_rest
        .the_status_answers_during_the_load_and_during_the_batch(&mut held)
        .await;
    let report = at_rest.land(held).await;
    assert_eq!(report.saved, vec![at_rest.runtime_id.clone()]);
    let after = committed_reads(&at_rest.store, &at_rest.runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &at_rest.committed),
        Vec::<&str>::new(),
        "the session reads as it did before its documents were saved whole"
    );
}

// Then the document: the reads built from the body wait while the host
// holds the read of the session's rows, and answer once the body is in
// memory, with the batch that saves the documents whole still at the host.
#[tokio::test(start_paused = true)]
async fn a_read_of_the_document_of_a_session_at_rest_does_not_wait_for_the_batch_that_saves_it_whole()
 {
    let at_rest = AtRest::open(Left::Segmented).await;
    let mut held = at_rest.start(at_rest.whole_document_save()).await;
    at_rest
        .the_body_reads_wait_for_the_load_and_not_for_the_batch(&mut held)
        .await;
    let report = at_rest.land(held).await;
    assert_eq!(report.saved, vec![at_rest.runtime_id.clone()]);
    let after = committed_reads(&at_rest.store, &at_rest.runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &at_rest.committed),
        Vec::<&str>::new(),
        "the session reads as it did before its documents were saved whole"
    );
}

// A session whose pinned boot facts predate the ops fold. The open keeps
// its body on the host and lists it as holding work, since its boot facts
// may leave work out. Its catalog entry and lifecycle record are in memory
// like any session's, so its status answers during a save as any other's.
#[tokio::test(start_paused = true)]
async fn the_status_of_a_session_whose_boot_facts_predate_the_ops_fold_answers_while_its_save_loads_its_body()
 {
    let mut at_rest = AtRest::open(Left::BeforeTheOpsFold).await;
    assert!(
        at_rest
            .store
            .list_runtimes_with_recovery_work()
            .await
            .expect("the obligation scan")
            .contains(&at_rest.runtime_id),
        "the scan lists a session whose boot facts predate the ops fold"
    );
    let commit = at_rest.document_commit();
    let mut held = at_rest.start(commit).await;
    at_rest
        .the_status_answers_during_the_load_and_during_the_batch(&mut held)
        .await;
    at_rest.land(held).await;
    let after = committed_reads(&at_rest.store, &at_rest.runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        differing(&after, &at_rest.committed),
        DOCUMENT_READS.to_vec(),
        "the new document shows once its batch landed"
    );
}

// A read that loads the body. No save is in flight: a read of the document
// of a session at rest takes the session's scope and loads the body. While
// the host holds that read of the body the status reads answer at once, and
// a second read of the document waits with the first: both answer once the
// body is in memory. The same while the documents of every session are
// examined, which reads the session's rows under its scope and loads no
// body.
#[tokio::test(start_paused = true)]
async fn the_status_of_a_session_at_rest_answers_while_a_read_loads_its_body() {
    let at_rest = AtRest::open(Left::AsSaved).await;
    let first = {
        let store = Arc::clone(&at_rest.store);
        let runtime_id = at_rest.runtime_id.clone();
        async move { store.load_whole_blob_store_authority(&runtime_id).await }
    };
    let held = at_rest.start(first).await;
    at_rest
        .status_answers_the_committed_state("while the host held a read of its body")
        .await;
    let second = start_read(
        &at_rest.store,
        &at_rest.runtime_id,
        "load_committed_whole_blob_snapshot",
    );
    tokio::time::sleep(AT_ONCE).await;
    assert!(
        !second.is_finished() && !held.call.is_finished(),
        "a read of the document answered while the body was on the host"
    );
    release_body_reads(&at_rest.host, &held.body_reads);
    assert_eq!(
        text_of(held.call.await.expect("the first read's task")),
        at_rest.committed["load_whole_blob_store_authority"]
    );
    assert_eq!(
        second.await.expect("the second read's task"),
        at_rest.committed["load_committed_whole_blob_snapshot"]
    );

    let at_rest = AtRest::open(Left::Segmented).await;
    let examination = {
        let store = Arc::clone(&at_rest.store);
        async move { store.sessions_holding_segments().await }
    };
    let held = at_rest.start(examination).await;
    at_rest
        .status_answers_the_committed_state("while the host held a read of its rows")
        .await;
    release_body_reads(&at_rest.host, &held.body_reads);
    let found = held
        .call
        .await
        .expect("the examination's task")
        .expect("the examination");
    assert_eq!(found.segmented, vec![at_rest.runtime_id.clone()]);
    assert_eq!(
        differing(
            &committed_reads(&at_rest.store, &at_rest.runtime_id).await,
            &at_rest.committed
        ),
        Vec::<&str>::new()
    );
}

// A session whose rows on the host lack its document, or lack its stored
// authority: a damaged scope. Memory answers a conflict for its document
// either way. Its status is in memory like any session's, and answers
// during its first save after a restart as any session's does: while the
// host holds the read of its body, and while it holds the batch.
#[tokio::test(start_paused = true)]
async fn the_status_of_a_session_whose_document_or_authority_is_missing_answers_during_its_first_save()
 {
    for left in [Left::WithoutItsDocument, Left::WithoutItsAuthority] {
        let at_rest = AtRest::open(left).await;
        let mut held = at_rest.start(at_rest.lifecycle_commit()).await;
        at_rest
            .the_status_answers_during_the_load_and_during_the_batch(&mut held)
            .await;
        at_rest.land(held).await;
        let after = reads_of(&at_rest.store, &at_rest.runtime_id, &STATUS_READS).await;
        assert_eq!(waited(&after), Vec::<&str>::new());
        assert_eq!(
            differing(&after, &at_rest.committed),
            STATUS_READS.to_vec(),
            "the retired lifecycle shows in the status once its batch landed"
        );
        let document = answer_of(
            &at_rest.store,
            &at_rest.runtime_id,
            "load_committed_whole_blob_snapshot",
        )
        .await;
        assert!(
            document.starts_with("refused: SessionPersistenceAuthorityConflict"),
            "the document of such a session answers the conflict: {document}"
        );
    }
}

// A session no call has named since the realm was opened, while a listing
// waits for another session's save. That save is with the host; a listing
// of every session waits for it, for the store's gate whole; and a call
// that takes a share of the gate after the listing queues behind it. The
// session nobody has named has no view yet. Its first status read builds
// one by taking the session's scope, which is free, without the gate: the
// status answers at once all the same, and loads no body.
#[tokio::test(start_paused = true)]
async fn the_status_of_a_session_no_call_has_named_answers_while_a_listing_waits_for_another_sessions_save()
 {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let (_session, quiet, _base) = committed_session(&opened.1).await;
    let (mut busy_session, busy, _base) = committed_session(&opened.1).await;
    let committed = committed_reads(&opened.1, &quiet).await;
    let (_realm, store) = reopen(&host, opened).await;
    let store = Arc::new(store);

    let gate = hold_commits(&host);
    busy_session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &busy, &busy_session).await;
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            store
                .list_runtime_session_catalog_entries(meerkat_core::SessionFilter::default())
                .await
        })
    };
    let mut yields = 0;
    while store.whole_gate_calls_for_test().1 != Some("list_runtime_session_catalog_entries") {
        assert!(
            yields < 10_000 && !listing.is_finished(),
            "the listing waits for the gate whole behind the save"
        );
        yields += 1;
        tokio::task::yield_now().await;
    }
    assert!(
        !store.has_committed_session_for_test(&quiet),
        "no call has named the session, and it has no view"
    );

    let status = reads_of(&store, &quiet, &STATUS_READS).await;
    assert!(
        !save.is_finished() && !listing.is_finished(),
        "the host still holds the other session's batch, and the listing waits for it"
    );
    assert_eq!(
        waited(&status),
        Vec::<&str>::new(),
        "these status reads waited behind the listing"
    );
    assert_eq!(differing(&status, &committed), Vec::<&str>::new());

    release_commits(&host, &gate);
    save.await.unwrap().expect("the document commit lands");
    listing
        .await
        .unwrap()
        .expect("the listing answers after the save");
    assert!(
        !store.runtime_loaded_for_test(&quiet.0).await,
        "no status read loaded the session's body"
    );
}

// A status read in the moment a session has no view. An adopted batch takes
// the session's view out, and the call that landed it publishes the view
// again before it lets the session go: a read that falls between the two
// finds none. It does not go to the back of whatever waits for the store's
// gate: it answers at that publish. The row makes the moment last. The
// session's save is with the host and its view is taken out; another
// session's save is with the host too; a listing waits for the gate whole
// behind both; and the session's status reads begin. When the session's
// batch lands they answer the state it committed, while the other session's
// save is still with the host and the listing still waits.
#[tokio::test(start_paused = true)]
async fn a_status_read_that_finds_no_view_answers_at_the_next_publish_and_not_behind_a_listing() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let (mut other_session, other, _base) = committed_session(&store).await;

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    other_session.push(Message::User(UserMessage::text("the next turn")));
    let other_save = start_document_commit(&host, &store, &other, &other_session).await;
    store.drop_committed_session_for_test(&runtime_id);
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move {
            store
                .list_runtime_session_catalog_entries(meerkat_core::SessionFilter::default())
                .await
        })
    };
    let mut yields = 0;
    while store.whole_gate_calls_for_test().1 != Some("list_runtime_session_catalog_entries") {
        assert!(
            yields < 10_000 && !listing.is_finished(),
            "the listing waits for the gate whole behind the saves"
        );
        yields += 1;
        tokio::task::yield_now().await;
    }

    let begun_without_a_view: Vec<(&'static str, tokio::task::JoinHandle<String>)> = STATUS_READS
        .iter()
        .map(|&name| (name, start_read(&store, &runtime_id, name)))
        .collect();
    tokio::time::sleep(AT_ONCE).await;
    for (name, read) in &begun_without_a_view {
        assert!(
            !read.is_finished(),
            "{name} answered while the session had no view and its save held it"
        );
    }

    // The host answers the session's batch, the first it kept, and keeps
    // the other session's.
    gate.notify_one();
    save.await.unwrap().expect("the document commit lands");
    let landed = tokio::time::Instant::now();
    let mut told = BTreeMap::new();
    for (name, read) in begun_without_a_view {
        let answer = tokio::time::timeout(AT_ONCE, read)
            .await
            .unwrap_or_else(|_| {
                panic!("{name} waited behind the listing once the session's batch had landed")
            })
            .expect("the read's task");
        told.insert(name, answer);
    }
    assert_eq!(
        tokio::time::Instant::now(),
        landed,
        "a status read took time once the session's batch had landed"
    );
    assert!(
        !other_save.is_finished() && !listing.is_finished(),
        "the host still holds the other session's batch, and the listing waits for it"
    );

    release_commits(&host, &gate);
    other_save
        .await
        .unwrap()
        .expect("the other document commit lands");
    listing
        .await
        .unwrap()
        .expect("the listing answers after the saves");
    assert_eq!(
        told,
        reads_of(&store, &runtime_id, &STATUS_READS).await,
        "the reads answered the state the session's save committed"
    );
}

// A read that leaves the session's queue with a call behind it. The save of
// a session at rest holds the session while the host has the read of its
// body. A read of the document queues for the session, and behind it a read
// outside the list, which no view answers. The body arrives: the first read
// answers from the full view and leaves the queue, with the save's batch
// still at the host. The call behind it is not lost with it: the queue
// counts it alone now, it gets the session once the save has landed, and
// then nothing is queued for the session.
#[tokio::test(start_paused = true)]
async fn a_read_that_leaves_the_sessions_queue_leaves_the_call_behind_it_in_place() {
    let mut at_rest = AtRest::open(Left::AsSaved).await;
    let scope = crate::store::spi::handoff::LockKey::Scope(ScopeId::new(
        crate::store::spi::RUNTIME_FAMILY,
        at_rest.runtime_id.0.clone(),
    ));
    let commit = at_rest.document_commit();
    let mut held = at_rest.start(commit).await;
    let leaving = start_read(
        &at_rest.store,
        &at_rest.runtime_id,
        "load_whole_blob_store_authority",
    );
    tokio::time::sleep(AT_ONCE).await;
    let behind = {
        let store = Arc::clone(&at_rest.store);
        let runtime_id = at_rest.runtime_id.clone();
        tokio::spawn(async move { store.load_input_states(&runtime_id).await })
    };
    tokio::time::sleep(AT_ONCE).await;
    assert!(!leaving.is_finished() && !behind.is_finished());
    assert_eq!(
        at_rest.realm.handoff().queued_for(&scope),
        2,
        "both reads are queued for the session"
    );

    at_rest.until_the_host_holds_the_batch(&mut held).await;
    assert_eq!(
        tokio::time::timeout(AT_ONCE, leaving)
            .await
            .expect("the read of the document answers once the body is in memory")
            .expect("the read's task"),
        at_rest.committed["load_whole_blob_store_authority"]
    );
    tokio::time::sleep(AT_ONCE).await;
    assert!(
        !behind.is_finished(),
        "a read outside the list waits for the save"
    );
    assert_eq!(
        at_rest.realm.handoff().queued_for(&scope),
        1,
        "the read that answered left the queue, and the call behind it stayed"
    );

    at_rest.land(held).await;
    tokio::time::timeout(AT_ONCE, behind)
        .await
        .expect("the call behind gets the session once the save has landed")
        .expect("the read's task")
        .expect("the input states");
    assert_eq!(at_rest.realm.handoff().queued_for(&scope), 0);
}

// The moment between a call's take of a session's scope and its publish of
// the session's status. Two things run in it: the check that the scope
// takes calls, which waits for nothing, and memory's own reads of the
// status, which wait for the in-memory image's lock and for nothing else.
// The row makes the moment last by holding that lock, as a step in memory
// does while it runs. The save of a session at rest takes the session's
// scope and stands there. The session's status reads begin: they find no
// view and the scope taken, so they wait, and the host has been asked
// nothing. The row lets the image's lock go. The save publishes the status
// and the reads answer the committed state at once, while the host still
// holds the save's read of the body, which is the first thing the save asks
// of it, and no batch has been sent. So what a status read can wait for
// behind a call that has just taken its session is memory's own reads, and
// no store call of that call.
#[tokio::test(start_paused = true)]
async fn a_status_read_that_finds_the_scope_just_taken_answers_at_the_publish_before_the_call_asks_the_host()
 {
    let mut at_rest = AtRest::open(Left::AsSaved).await;
    let sessions_scope = at_rest.realm.cell(&ScopeId::new(
        crate::store::spi::RUNTIME_FAMILY,
        at_rest.runtime_id.0.clone(),
    ));
    let body_reads = hold_body_reads(&at_rest.host);
    let commits = hold_commits(&at_rest.host);
    let asked_of_the_host = at_rest.host.read_count();
    let read = at_rest.host.session_reads_started.load(Ordering::Acquire);
    let sent = at_rest.host.commits_started.load(Ordering::Acquire);
    let commit = at_rest.document_commit();
    let store = Arc::clone(&at_rest.store);
    let image = store.hold_image_lock_for_test().await;

    let mut save = tokio::spawn(commit);
    let mut yields = 0;
    while at_rest.realm.handoff().holder_of_cell(&sessions_scope) != Some("commit_session_snapshot")
    {
        assert!(
            yields < 10_000 && !save.is_finished(),
            "the save takes the session's scope"
        );
        yields += 1;
        tokio::task::yield_now().await;
    }
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !at_rest
            .store
            .has_committed_session_for_test(&at_rest.runtime_id),
        "the save has the scope and has not published: memory's reads wait for the image's lock"
    );
    let begun: Vec<(&'static str, tokio::task::JoinHandle<String>)> = STATUS_READS
        .iter()
        .map(|&name| (name, start_read(&at_rest.store, &at_rest.runtime_id, name)))
        .collect();
    tokio::time::sleep(AT_ONCE).await;
    for (name, read) in &begun {
        assert!(
            !read.is_finished(),
            "{name} answered while the session had no view and its scope was taken"
        );
    }
    assert_eq!(
        at_rest.host.read_count(),
        asked_of_the_host,
        "the save has asked the host nothing yet"
    );

    drop(image);
    let let_go = tokio::time::Instant::now();
    for (name, read) in begun {
        let answer = tokio::time::timeout(AT_ONCE, read)
            .await
            .unwrap_or_else(|_| {
                panic!("{name} waited for the save once the image's lock was let go")
            })
            .expect("the read's task");
        assert_eq!(answer, at_rest.committed[name], "{name}");
    }
    assert_eq!(
        tokio::time::Instant::now(),
        let_go,
        "a status read took time once the save could publish"
    );
    until_the_body_read_is_with_the_host(&at_rest.host, read, &mut save).await;
    assert_eq!(
        at_rest.host.commits_started.load(Ordering::Acquire),
        sent,
        "no batch was sent before the reads answered"
    );
    assert!(
        !save.is_finished(),
        "the host still holds the save's read of the body"
    );

    release_body_reads(&at_rest.host, &body_reads);
    until_the_batch_is_with_the_host(&at_rest.host, sent, &mut save).await;
    release_commits(&at_rest.host, &commits);
    save.await
        .expect("the save's task")
        .expect("the save lands");
}

/// A keyed delivery to `runtime_id`: the change of the session's delivery
/// authority that binds a continuation key in the same batch. Every delivery
/// this makes is under one key, so the first binds it and a later one is
/// told that it is bound. The call locks the key's scope and the session's,
/// the key's first.
fn keyed_delivery(
    store: &Arc<SpiRuntimeStore>,
    runtime_id: &LogicalRuntimeId,
) -> impl std::future::Future<Output = Result<KeyedRuntimeDeliveryCasOutcome, RuntimeStoreError>>
+ Send
+ 'static {
    let store = Arc::clone(store);
    let runtime_id = runtime_id.clone();
    async move {
        store
            .compare_and_swap_runtime_delivery_authority_with_key_binding(
                &runtime_id,
                None,
                RuntimeDeliveryAuthorityRecord::from_parts(1, b"an authority".to_vec()),
                RuntimeDeliveryStoreRecord::from_parts("a delivery", 1, b"a submission".to_vec()),
                ContinuationKeyBinding {
                    owner: "an owner".to_string(),
                    key: "a key".to_string(),
                    address: runtime_id.clone(),
                    delivery_id: "a delivery".to_string(),
                    submission_digest: "a digest".to_string(),
                    committed_at_ms: 1,
                },
            )
            .await
    }
}

// A session's first call after a restart can be one that takes two scopes.
// A keyed delivery changes the session's delivery authority and binds a
// continuation key in one batch: it locks the key's scope and the session's,
// the key's first. Two sessions at rest are sent a delivery under the same
// key. The first call has the key and its own session, and the host holds
// its batch. The second call waits for the key, and has nothing of its
// session yet. Once the first has landed, the second takes the key and its
// session, publishes the session's status before it asks the host for
// anything, and loads the session's body, a read the host holds.
//
// The session's status answers at once in both waits. While its call waits
// for the key, a read builds the session's view itself: no call has the
// session's scope. While the call loads the body, the view is the one the
// call published; the row runs once more without a read during the first
// wait, so that this publish is the only one. The second call ends without
// a batch: the key is bound to the first session.
#[tokio::test(start_paused = true)]
async fn the_status_of_a_session_answers_while_its_first_call_waits_for_a_key_and_while_that_call_loads_its_body()
 {
    async fn the_status_is_the_committed_one(
        store: &SpiRuntimeStore,
        runtime_id: &LogicalRuntimeId,
        committed: &BTreeMap<&'static str, String>,
        when: &str,
    ) {
        let status = reads_of(store, runtime_id, &STATUS_READS).await;
        assert_eq!(
            waited(&status),
            Vec::<&str>::new(),
            "these status reads of the session waited {when}"
        );
        assert_eq!(
            differing(&status, committed),
            Vec::<&str>::new(),
            "these status reads answered something other than the committed state {when}"
        );
    }

    for read_while_the_call_waits_for_the_key in [true, false] {
        let host = Arc::new(TestHost::new());
        let opened = open(&host).await;
        let (_session, first, _base) = committed_session(&opened.1).await;
        let (_session, second, _base) = committed_session(&opened.1).await;
        let committed = committed_reads(&opened.1, &second).await;
        let (realm, store) = reopen(&host, opened).await;
        let store = Arc::new(store);
        let sessions_scope = realm.cell(&ScopeId::new(
            crate::store::spi::RUNTIME_FAMILY,
            second.0.clone(),
        ));

        let commits = hold_commits(&host);
        let first_call = start_save(&host, keyed_delivery(&store, &first)).await;
        let mut second_call = tokio::spawn(keyed_delivery(&store, &second));
        tokio::time::sleep(AT_ONCE).await;
        assert!(
            !first_call.is_finished() && !second_call.is_finished(),
            "the host holds the first delivery's batch, and the second waits for the key"
        );
        assert_eq!(
            realm.handoff().holder_of_cell(&sessions_scope),
            None,
            "the call that waits for the key has nothing of its session"
        );
        assert!(
            !store.has_committed_session_for_test(&second),
            "no call has had the session since the open, and it has no view"
        );
        if read_while_the_call_waits_for_the_key {
            the_status_is_the_committed_one(
                &store,
                &second,
                &committed,
                "while the session's first call waited for the key",
            )
            .await;
            assert!(!second_call.is_finished());
        }

        let body_reads = hold_body_reads(&host);
        let read = host.session_reads_started.load(Ordering::Acquire);
        release_commits(&host, &commits);
        let bound = first_call
            .await
            .expect("the first delivery's task")
            .expect("the first delivery lands");
        assert!(
            matches!(bound, KeyedRuntimeDeliveryCasOutcome::Applied(_)),
            "the first delivery binds the key: {bound:?}"
        );
        until_the_body_read_is_with_the_host(&host, read, &mut second_call).await;
        assert!(
            store.has_committed_session_for_test(&second)
                && !store.has_committed_body_for_test(&second),
            "the call published the session's status before it asked the host for the body"
        );
        the_status_is_the_committed_one(
            &store,
            &second,
            &committed,
            "while the session's first call loaded its body",
        )
        .await;
        assert!(
            !second_call.is_finished(),
            "the host still holds the read of the session's body"
        );

        release_body_reads(&host, &body_reads);
        let told = second_call
            .await
            .expect("the second delivery's task")
            .expect("the second delivery answers");
        match told {
            KeyedRuntimeDeliveryCasOutcome::KeyAlreadyBound(binding) => {
                assert_eq!(
                    binding.address, first,
                    "the key is bound to the first session"
                );
            }
            other => panic!("the second delivery is told the key is bound: {other:?}"),
        }
    }
}

mod committed_view;
