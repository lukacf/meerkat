//! Rows for a read of a session whose save is with the host.
//!
//! A save changes the adapter's memory first and holds the session's scope
//! until its batch settled. These rows hold the batch at the host and read
//! the same session meanwhile: the read answers the committed state, the
//! state the host holds, and does not wait for the batch.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use meerkat_core::lifecycle::RunId;
use meerkat_core::types::{Message, UserMessage};

use super::test_host::TestHost;
use super::{SpiRealm, SpiRealmConfig, SpiRuntimeStore};
use crate::identifiers::LogicalRuntimeId;
use crate::store::{
    PreparedWholeBlobProvisionalTail, RuntimeStore, RuntimeStoreError, SerializedSessionSnapshot,
    WholeBlobStoreAuthority,
};

/// How long a read may take before a row calls it a wait. The rows run on a
/// paused clock, so a read that answers takes none of it.
const AT_ONCE: Duration = Duration::from_secs(1);

async fn open(host: &Arc<TestHost>) -> (Arc<SpiRealm>, Arc<SpiRuntimeStore>) {
    let realm = SpiRealm::open(Arc::clone(host) as _, SpiRealmConfig::default())
        .await
        .expect("realm opens");
    let store = SpiRuntimeStore::open(Arc::clone(&realm))
        .await
        .expect("store opens");
    (realm, Arc::new(store))
}

/// What one store read answered, as text; `WAITED` when it did not answer
/// within [`AT_ONCE`].
async fn told<T: std::fmt::Debug>(
    read: impl std::future::Future<Output = Result<T, RuntimeStoreError>>,
) -> String {
    match tokio::time::timeout(AT_ONCE, read).await {
        Ok(Ok(value)) => format!("{value:?}"),
        Ok(Err(error)) => format!("refused: {error:?}"),
        Err(_) => "WAITED".to_string(),
    }
}

/// The store reads a session read makes of one session, each by its method
/// name with what it answered.
async fn session_reads(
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
        "load_whole_blob_provisional_tail",
        told(store.load_whole_blob_provisional_tail(id)).await,
    );
    reads.insert(
        "load_machine_lifecycle_record",
        told(store.load_machine_lifecycle_record(id)).await,
    );
    reads.insert(
        "observe_machine_lifecycle",
        told(store.observe_machine_lifecycle(id)).await,
    );
    reads
}

/// The reads that waited, by name.
fn waited(reads: &BTreeMap<&'static str, String>) -> Vec<&'static str> {
    reads
        .iter()
        .filter(|(_, answer)| answer.as_str() == "WAITED")
        .map(|(name, _)| *name)
        .collect()
}

/// The reads the two sets answer differently, by name.
fn differing(
    one: &BTreeMap<&'static str, String>,
    other: &BTreeMap<&'static str, String>,
) -> Vec<&'static str> {
    one.iter()
        .filter(|(name, answer)| other.get(*name) != Some(*answer))
        .map(|(name, _)| *name)
        .collect()
}

/// A session with one committed document, and that document's authority.
async fn committed_session(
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
    let base = store
        .load_whole_blob_store_authority(&runtime_id)
        .await
        .unwrap()
        .expect("a committed base");
    (session, runtime_id, base)
}

fn snapshot_of(session: &meerkat_core::Session) -> SerializedSessionSnapshot {
    SerializedSessionSnapshot {
        session_snapshot: Arc::new(serde_json::to_vec(session).unwrap()),
    }
}

/// Hold every commit at the host from now on, and answer the gate that
/// lets one through.
fn hold_commits(host: &TestHost) -> Arc<tokio::sync::Notify> {
    let gate = Arc::new(tokio::sync::Notify::new());
    *host.commit_gate.lock().unwrap() = Some(Arc::clone(&gate));
    gate
}

/// Let the held commit through, and every later one.
fn release_commits(host: &TestHost, gate: &tokio::sync::Notify) {
    *host.commit_gate.lock().unwrap() = None;
    gate.notify_one();
}

/// Wait until the host has one more commit than `sent`: the save's batch is
/// with the host, held at its gate.
async fn until_the_batch_is_with_the_host(host: &TestHost, sent: u64) {
    while host.commits_started.load(Ordering::Acquire) == sent {
        tokio::task::yield_now().await;
    }
}

// The acceptance row. A run's round commit (the candidate document its run
// writes at every round) is with the host, which holds it. Every store read a
// session read makes of that session answers at once, and answers what it
// answered before the save: the committed state. None shows the round the
// save carries, which shows only once the batch landed.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_round_commit_the_host_holds_answers_the_committed_state_at_once()
{
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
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
    let before = session_reads(&store, &runtime_id).await;
    assert_eq!(waited(&before), Vec::<&str>::new(), "no save is in flight");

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

    let during = session_reads(&store, &runtime_id).await;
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
    save.await.unwrap().expect("the second round commit lands");
    let after = session_reads(&store, &runtime_id).await;
    assert_eq!(
        differing(&after, &before),
        vec!["load_whole_blob_provisional_tail"],
        "the round shows once its batch landed, and only then"
    );
}

// The same for a save that replaces the committed document: the stored
// authority, the boundary authority and the committed document a reader is
// told during the save are the ones of the document the host holds.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_document_commit_the_host_holds_answers_the_committed_document() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let before = session_reads(&store, &runtime_id).await;
    assert_eq!(waited(&before), Vec::<&str>::new(), "no save is in flight");

    let gate = hold_commits(&host);
    let sent = host.commits_started.load(Ordering::Acquire);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        let snapshot = snapshot_of(&session);
        tokio::spawn(async move { store.commit_session_snapshot(&runtime_id, snapshot).await })
    };
    until_the_batch_is_with_the_host(&host, sent).await;

    let during = session_reads(&store, &runtime_id).await;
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
    let after = session_reads(&store, &runtime_id).await;
    let changed = differing(&after, &before);
    assert!(
        changed.contains(&"load_whole_blob_store_authority")
            && changed.contains(&"load_committed_whole_blob_snapshot"),
        "the new document shows once its batch landed: {changed:?}"
    );
}

// A reader behind a store-wide read. A listing over every session waits for
// the store's gate while a save is with the host. A read of the session
// being saved still answers the committed state at once: it does not queue
// behind the listing either.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_save_the_host_holds_does_not_queue_behind_a_listing() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let before = session_reads(&store, &runtime_id).await;

    let gate = hold_commits(&host);
    let sent = host.commits_started.load(Ordering::Acquire);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        let snapshot = snapshot_of(&session);
        tokio::spawn(async move { store.commit_session_snapshot(&runtime_id, snapshot).await })
    };
    until_the_batch_is_with_the_host(&host, sent).await;
    let listing = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.list_runtime_delivery_authorities().await })
    };
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(!listing.is_finished(), "the listing waits for the save");

    let during = session_reads(&store, &runtime_id).await;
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

// Durability control. What a reader was told during a held save is on the
// host: the process ends with the batch still held (it never lands), another
// opens over the same host, and every read answers there what the reader
// was told.
#[tokio::test(start_paused = true)]
async fn what_a_read_was_told_during_a_held_save_is_on_the_host_after_the_process_ends() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open(&host).await;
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

    let _gate = hold_commits(&host);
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
    let during = session_reads(&store, &runtime_id).await;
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
    let (_realm, restarted) = open(&host).await;
    let on_the_host = session_reads(&restarted, &runtime_id).await;
    assert_eq!(
        differing(&on_the_host, &during),
        Vec::<&str>::new(),
        "the host does not hold what these reads told the reader during the save"
    );
}

// A failed save. The batch of a save is refused by the host. Its outcome is
// not the reader's to guess: from then on every read of the session answers
// the scope's refusal, as every call on it does, and none answers a state
// from before the save.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_save_failed_answers_the_refusal() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;

    let gate = hold_commits(&host);
    let sent = host.commits_started.load(Ordering::Acquire);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = {
        let store = Arc::clone(&store);
        let runtime_id = runtime_id.clone();
        let snapshot = snapshot_of(&session);
        tokio::spawn(async move { store.commit_session_snapshot(&runtime_id, snapshot).await })
    };
    until_the_batch_is_with_the_host(&host, sent).await;
    host.faults.lock().unwrap().conflict = 1;
    release_commits(&host, &gate);
    save.await
        .unwrap()
        .expect_err("the host refused the save's batch");

    let after = session_reads(&store, &runtime_id).await;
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
