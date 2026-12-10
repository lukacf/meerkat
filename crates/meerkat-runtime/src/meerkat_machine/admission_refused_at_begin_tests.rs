//! An input admission whose store refused the write where its transaction
//! begins: another writer held the database for longer than the busy
//! timeout, and the store answered busy before it wrote a row.
//!
//! The persistent driver applies an admission to the live machine first and
//! writes its rows second. A write that fails leaves the live machine ahead
//! of the store, and the session is marked as needing a reload
//! (`admission_commit`). That is the answer for a write that may have
//! reached the store in part or whose outcome is not known. A refusal where
//! the transaction begins is neither: nothing of the batch was written, and
//! the store says so in its typed error.
//!
//! The rows cover both admission write paths: inline, and the owned child
//! task a store that declares a commit outcome deadline (the SQLite store)
//! writes in.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::lost_admission_ack_tests::{
    ANSWER_BOUND, RELOAD_BOUND, keyed_prompt, registered_with_runtime_loop,
};
use super::tests::RuntimeCommitAtomicityStore;
use super::*;

use crate::accept::AcceptOutcome;
use crate::store::{DEFAULT_COMMIT_OUTCOME_DEADLINE, InMemoryRuntimeStore, RuntimeStoreError};

const REFUSED_TEXT: &str = "an admission whose write could not begin";
const REFUSED_KEY: &str = "admission-refused-where-its-write-begins";
const NEXT_TEXT: &str = "the admission after it";
const NEXT_KEY: &str = "admission-after-the-refused-one";

/// SQLite's primary result code for a database that stayed locked
/// (`SQLITE_BUSY`). Written out because these rows build without the
/// SQLite store.
const SQLITE_BUSY: i32 = 5;

/// The two ways an admission writes its delta.
#[derive(Clone, Copy, Debug)]
enum AdmissionWritePath {
    /// The store declares no commit outcome deadline: the admission writes
    /// inline, holding M and the driver.
    Inline,
    /// The store declares the default commit outcome deadline, as the SQLite
    /// store does: the admission writes in an owned child task that hands M
    /// and the driver back with the outcome.
    OwnedChild,
}

/// A persistent machine over `inner` through `write_path`, and the store
/// the machine writes through, which the test scripts.
fn machine_over(
    inner: &InMemoryRuntimeStore,
    write_path: AdmissionWritePath,
) -> (Arc<MeerkatMachine>, Arc<RuntimeCommitAtomicityStore>) {
    let store = Arc::new(RuntimeCommitAtomicityStore::pass_through(Arc::new(
        inner.clone(),
    )));
    if matches!(write_path, AdmissionWritePath::OwnedChild) {
        store.declare_commit_outcome_deadline(DEFAULT_COMMIT_OUTCOME_DEADLINE);
    }
    let machine = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine"),
    );
    (machine, store)
}

/// What the SQLite store answers when the write transaction of a batch
/// could not begin inside the busy timeout. Nothing of the batch was
/// written.
#[track_caller]
fn busy_where_the_write_begins() -> RuntimeStoreError {
    RuntimeStoreError::SqliteOperationFailed {
        primary_code: SQLITE_BUSY,
        extended_code: SQLITE_BUSY,
        path: "runtime.sqlite".to_string(),
        operation: "BEGIN IMMEDIATE",
        caller: std::panic::Location::caller(),
        message: "database is locked".to_string(),
    }
}

/// The ids of the inputs the store holds for the session.
async fn stored_input_ids(inner: &InMemoryRuntimeStore, session_id: &SessionId) -> Vec<InputId> {
    inner
        .load_input_states_strict(&LogicalRuntimeId::for_session(session_id))
        .await
        .expect("read the store's inputs")
        .into_iter()
        .map(|row| row.state.input_id)
        .collect()
}

/// Admit `input` while the store refuses its write where the transaction
/// begins. Answers what the admission answered.
async fn admit_refused_where_the_write_begins(
    machine: &Arc<MeerkatMachine>,
    store: &RuntimeCommitAtomicityStore,
    session_id: &SessionId,
    input: crate::Input,
) -> Result<AcceptOutcome, RuntimeDriverError> {
    store.refuse_next_admission_commit(input.id(), busy_where_the_write_begins());
    tokio::time::timeout(
        ANSWER_BOUND,
        machine.accept_input_with_completion(session_id, input),
    )
    .await
    .expect("the refused admission answers")
    .map(|(outcome, _)| outcome)
}

/// A write refused where its transaction begins wrote nothing, so the
/// session's live state and its store can be brought to agree without a
/// reload: the refused admission is not answered as admitted, the session
/// is not left needing a reload, and the next admission is admitted and
/// stored.
async fn a_write_refused_where_it_begins_leaves_the_session_admitting(
    write_path: AdmissionWritePath,
) {
    let inner = InMemoryRuntimeStore::new();
    let (machine, store) = machine_over(&inner, write_path);
    let session_id = registered_with_runtime_loop(&machine).await;

    let refused = admit_refused_where_the_write_begins(
        &machine,
        &store,
        &session_id,
        keyed_prompt(REFUSED_TEXT, REFUSED_KEY),
    )
    .await;
    let stored_after_refusal = stored_input_ids(&inner, &session_id).await;
    let reload_required = machine.durability_reload_required(&session_id).await;

    let next_input = keyed_prompt(NEXT_TEXT, NEXT_KEY);
    let next_id = next_input.id().clone();
    let next = tokio::time::timeout(
        ANSWER_BOUND,
        machine.accept_input_with_completion(&session_id, next_input),
    )
    .await
    .expect("the next admission answers")
    .map(|(outcome, _)| outcome);
    let stored_after_next = stored_input_ids(&inner, &session_id).await;

    assert!(
        refused.is_err(),
        "{write_path:?}: an admission whose write was refused is not answered as admitted: \
         {refused:?}"
    );
    assert!(
        stored_after_refusal.is_empty(),
        "{write_path:?}: the refused write wrote nothing: {stored_after_refusal:?}"
    );
    assert!(
        reload_required.is_none(),
        "{write_path:?}: nothing of the refused admission reached the store, so the session \
         needs no reload: {reload_required:?}; the refused admission answered {refused:?}; the \
         next admission answered {next:?}"
    );
    assert!(
        matches!(
            &next,
            Ok(AcceptOutcome::Accepted { input_id, .. }) if input_id == &next_id
        ),
        "{write_path:?}: the next admission is admitted: {next:?}"
    );
    assert_eq!(
        stored_after_next,
        vec![next_id],
        "{write_path:?}: the store holds the next input and nothing of the refused one"
    );
}

#[tokio::test]
async fn a_write_refused_where_it_begins_leaves_the_session_admitting_inline() {
    a_write_refused_where_it_begins_leaves_the_session_admitting(AdmissionWritePath::Inline).await;
}

#[tokio::test]
async fn a_write_refused_where_it_begins_leaves_the_session_admitting_owned_child() {
    a_write_refused_where_it_begins_leaves_the_session_admitting(AdmissionWritePath::OwnedChild)
        .await;
}

/// The way out a session has today once such a refusal has marked it: the
/// reload of the degraded registration settles within its bound and
/// replaces the registration with a cold successor that is ready. The store
/// holds nothing of the refused input, so the same input sent again, under
/// the same idempotency key, is admitted as a new input and stored once.
async fn a_reload_after_a_write_refused_where_it_begins_admits_the_input_again(
    write_path: AdmissionWritePath,
) {
    let inner = InMemoryRuntimeStore::new();
    let (machine, store) = machine_over(&inner, write_path);
    let session_id = registered_with_runtime_loop(&machine).await;
    let witness = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("exact registration");

    let refused = admit_refused_where_the_write_begins(
        &machine,
        &store,
        &session_id,
        keyed_prompt(REFUSED_TEXT, REFUSED_KEY),
    )
    .await;
    assert!(
        refused.is_err(),
        "{write_path:?}: an admission whose write was refused is not answered as admitted: \
         {refused:?}"
    );
    let required = machine
        .durability_reload_required(&session_id)
        .await
        .expect("the row is about a session the refusal has marked");
    assert_eq!(required.operation, "admission_commit");

    let disposition = tokio::time::timeout(
        RELOAD_BOUND,
        machine.recover_or_discard_reload_required_registration_if_current(&witness),
    )
    .await
    .expect("the reload settles")
    .expect("the reload runs");
    assert_eq!(
        disposition,
        ReloadRequiredRegistrationDisposition::Discarded,
        "{write_path:?}: the reload replaces the degraded registration"
    );
    assert_ne!(
        machine
            .current_session_registration_witness(&session_id)
            .await
            .expect("the cold successor is registered"),
        witness,
        "{write_path:?}: the reload publishes a distinct successor"
    );
    assert!(
        machine.is_durability_ready(&session_id).await,
        "{write_path:?}: the cold install is ready"
    );
    assert!(
        stored_input_ids(&inner, &session_id).await.is_empty(),
        "{write_path:?}: the store holds nothing of the refused input"
    );

    let again = keyed_prompt(REFUSED_TEXT, REFUSED_KEY);
    let again_id = again.id().clone();
    let resubmitted = tokio::time::timeout(
        ANSWER_BOUND,
        machine.accept_input_with_completion(&session_id, again),
    )
    .await
    .expect("the resubmission answers")
    .map(|(outcome, _)| outcome);
    assert!(
        matches!(
            &resubmitted,
            Ok(AcceptOutcome::Accepted { input_id, .. }) if input_id == &again_id
        ),
        "{write_path:?}: the input sent again is admitted as a new input: {resubmitted:?}"
    );
    assert_eq!(
        stored_input_ids(&inner, &session_id).await,
        vec![again_id],
        "{write_path:?}: the store holds the input once"
    );
}

#[tokio::test]
async fn a_reload_after_a_write_refused_where_it_begins_admits_the_input_again_inline() {
    a_reload_after_a_write_refused_where_it_begins_admits_the_input_again(
        AdmissionWritePath::Inline,
    )
    .await;
}

#[tokio::test]
async fn a_reload_after_a_write_refused_where_it_begins_admits_the_input_again_owned_child() {
    a_reload_after_a_write_refused_where_it_begins_admits_the_input_again(
        AdmissionWritePath::OwnedChild,
    )
    .await;
}
